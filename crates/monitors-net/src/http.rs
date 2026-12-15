//! Monitor type `http` and the request shared with `keyword` / `json-query`.
//! Upstream: `server/model/monitor.js` `beat()` (http branch), `makeAxiosRequest`.
use std::time::{Duration, Instant};

use reqwest::redirect;
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckFailure, CheckResult, MonitorType, TlsInfo};
use serde_json::Value;

use crate::common::{self, cfg_bool, cfg_num, cfg_str};
use crate::ntlm;

pub struct Http;

/// Fields of the http form, shared by keyword and json-query.
pub fn http_fields() -> Vec<Field> {
    let mut f = vec![
        common::http_method_field(),
        Field::select(
            "httpBodyEncoding",
            "Body Encoding",
            &[("json", "JSON"), ("form", "Form Data"), ("xml", "XML")],
        )
        .default_value("json"),
        Field::textarea("body", "Body"),
        common::headers_field(),
        Field::number("maxredirects", "Max. Redirects")
            .default_value(10)
            .help("Maximum number of redirects to follow. Set to 0 to disable redirects."),
        Field::bool("saveErrorResponse", "Save HTTP Error Response for Notifications")
            .default_value(true)
            .help("Stores the HTTP response and makes it available to notification templates as heartbeatJSON.response"),
        Field::bool("saveResponse", "Save HTTP Success Response for Notifications")
            .default_value(false)
            .help("Stores the HTTP response and makes it available to notification templates as heartbeatJSON.response")
            .show_when("saveErrorResponse", &["true"]),
        Field::number("responseMaxLength", "Response Max Length (bytes)")
            .default_value(1024)
            .help("Maximum size of response data to store. Set to 0 for unlimited. Larger responses will be truncated. Default: 1024 (1KB)")
            .show_when("saveErrorResponse", &["true"]),
        Field::bool("cacheBust", "Cache Buster")
            .default_value(false)
            .help("Add a random query parameter (ruptime_cachebuster) to avoid cached responses."),
        common::ip_family_field(),
    ];
    f.extend(common::auth_fields(common::HTTP_AUTH_METHODS));
    f
}

/// Result of a request whose status code was accepted.
pub struct HttpResponse {
    /// "200 - OK"
    pub msg: String,
    pub body: String,
    pub ping: f64,
    pub tls: Option<TlsInfo>,
    pub status: u16,
    /// The body was longer than `MAX_BODY` and `body` holds only its start.
    pub truncated: bool,
    /// Body to store with the beat (`saveResponse`), also when a later keyword/query check fails.
    pub saved: Option<String>,
}

impl HttpResponse {
    /// DOWN after the request itself succeeded (keyword or query mismatch).
    pub fn fail(self, msg: String) -> anyhow::Error {
        CheckFailure {
            msg,
            response: self.saved,
            tls: self.tls,
        }
        .into()
    }

    pub fn up(self, msg: String) -> CheckResult {
        CheckResult {
            tls: self.tls,
            response: self.saved,
            ..CheckResult::up(msg, Some(self.ping))
        }
    }
}

fn build_client(
    ctx: &CheckContext,
    timeout: Duration,
    host: &str,
) -> anyhow::Result<(reqwest::Client, std::sync::Arc<common::ChainRecorder>)> {
    let m = &ctx.monitor;
    let cfg = &m.config;
    // axios `maxRedirects` (default 10 in the form); 0 disables following.
    let max = cfg_num(cfg, "maxredirects").map_or(10, |v| v.max(0.0) as usize);
    let policy = redirect::Policy::custom(move |attempt| {
        if max == 0 {
            attempt.stop()
        } else if attempt.previous().len() > max {
            attempt.error("Maximum number of redirects exceeded")
        } else {
            attempt.follow()
        }
    });
    let auth = cfg_str(cfg, "authMethod");
    let no_mtls = Default::default();
    let (tls, recorder) = common::recording_tls_config(
        if auth == Some("mtls") { cfg } else { &no_mtls },
        host,
        m.ignore_tls,
    )?;
    let mut b = reqwest::Client::builder()
        .user_agent(common::USER_AGENT)
        .timeout(timeout)
        .redirect(policy)
        // fresh jar per check, kept across its redirects (upstream CookieJar)
        .cookie_store(true)
        .tls_backend_preconfigured(tls);
    if auth == Some("ntlm") {
        // NTLM authenticates the connection: both handshake requests must share one
        b = b.http1_only().pool_max_idle_per_host(1);
    }
    if let Some(p) = ctx.proxy.as_ref().filter(|p| p.active) {
        b = b.proxy(common::reqwest_proxy(p)?);
    }
    b = common::apply_ip_family(b, cfg);
    Ok((b.build()?, recorder))
}

/// Body + content type per `httpBodyEncoding`.
fn body(
    cfg: &ruptime_plugin::ruptime_core::JsonMap,
) -> anyhow::Result<Option<(String, &'static str)>> {
    let Some(raw) = cfg_str(cfg, "body").filter(|b| !b.trim().is_empty()) else {
        return Ok(None);
    };
    Ok(match cfg_str(cfg, "httpBodyEncoding").unwrap_or("json") {
        "form" => Some((raw.to_string(), "application/x-www-form-urlencoded")),
        "xml" => Some((raw.to_string(), "text/xml; charset=utf-8")),
        "json" => {
            let v: Value = serde_json::from_str(raw)
                .map_err(|e| anyhow::anyhow!("Your JSON body is invalid. {e}"))?;
            Some((v.to_string(), "application/json"))
        }
        // unknown encodings send no body, as upstream
        _ => None,
    })
}

/// Bodies past this are cut off: a check never needs more, and an endless body must not fill memory.
const MAX_BODY: usize = 10 * 1024 * 1024;
pub(crate) const TRUNCATED: &str = "Response body is larger than 10 MB, so it cannot be checked";

/// The body, read up to `MAX_BODY` bytes, and whether more followed.
async fn read_body(mut res: reqwest::Response) -> Result<(Vec<u8>, bool), reqwest::Error> {
    let mut buf = Vec::new();
    while let Some(chunk) = res.chunk().await? {
        if buf.len() + chunk.len() > MAX_BODY {
            buf.extend_from_slice(&chunk[..MAX_BODY - buf.len()]);
            return Ok((buf, true));
        }
        buf.extend_from_slice(&chunk);
    }
    Ok((buf, false))
}

/// Reads a body to its end without keeping it (NTLM needs the same connection for the next step).
async fn drain_body(mut res: reqwest::Response) {
    while let Ok(Some(_)) = res.chunk().await {}
}

/// Random base36 string like `Math.random().toString(36).substring(2)`.
fn cache_buster() -> String {
    let mut n: u64 = rand::random();
    let mut s = String::new();
    while n > 0 {
        let d = (n % 36) as u32;
        s.push(char::from_digit(d, 36).unwrap_or('0'));
        n /= 36;
    }
    s
}

/// The `NTLM <type 2>` challenge of a 401 response.
fn ntlm_challenge(res: &reqwest::Response) -> Option<String> {
    res.headers()
        .get_all(reqwest::header::WWW_AUTHENTICATE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .find_map(|v| v.trim().strip_prefix("NTLM "))
        .map(|c| c.trim().to_string())
}

/// The http/keyword/json-query request. `Err` carries the upstream DOWN message, as a
/// `CheckFailure` with the TLS info and (for `saveErrorResponse`) the body where there is one.
pub async fn request(ctx: &CheckContext) -> anyhow::Result<HttpResponse> {
    let m = &ctx.monitor;
    let cfg = &m.config;
    let url_str = m
        .url
        .as_deref()
        .filter(|u| !u.is_empty())
        .ok_or_else(|| anyhow::anyhow!("URL is required"))?;
    let mut url = url::Url::parse(url_str).map_err(|e| anyhow::anyhow!("Invalid URL: {e}"))?;
    let timeout = common::timeout(m);
    let start = Instant::now();

    let ntlm = cfg_str(cfg, "authMethod") == Some("ntlm");
    let mut ntlm_negotiating = ntlm;
    let mut auth = if ntlm {
        Some(ntlm::negotiate())
    } else {
        common::auth_header(&ctx.http, m).await?
    };
    let body = body(cfg)?;
    let custom_headers: serde_json::Map<String, Value> = match cfg_str(cfg, "headers") {
        Some(h) => serde_json::from_str(h)
            .map_err(|e| anyhow::anyhow!("Headers are not valid JSON: {e}"))?,
        None => Default::default(),
    };
    if cfg_bool(cfg, "cacheBust") {
        url.query_pairs_mut()
            .append_pair("ruptime_cachebuster", &cache_buster());
    }
    let method = reqwest::Method::from_bytes(
        cfg_str(cfg, "method")
            .unwrap_or("GET")
            .to_uppercase()
            .as_bytes(),
    )?;
    let (client, recorder) = build_client(ctx, timeout, url.host_str().unwrap_or(""))?;
    // upstream reads the certificate on `secureConnect`, which a rejected handshake never reaches
    let tls = || {
        recorder
            .tls_info(ctx.now)
            .filter(|t| t.valid || m.ignore_tls)
    };
    let fail = |msg: String, response: Option<String>| -> anyhow::Error {
        CheckFailure {
            msg,
            response,
            tls: tls(),
        }
        .into()
    };

    let mut retried_oauth = false;
    let res = loop {
        use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
        let mut headers = HeaderMap::new();
        headers.insert(
            reqwest::header::ACCEPT,
            HeaderValue::from_static("text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,image/apng,*/*;q=0.8,application/signed-exchange;v=b3;q=0.9"),
        );
        if let Some((_, ct)) = &body {
            headers.insert(reqwest::header::CONTENT_TYPE, HeaderValue::from_static(ct));
        }
        if let Some(a) = &auth {
            headers.insert(reqwest::header::AUTHORIZATION, HeaderValue::from_str(a)?);
        }
        // custom headers replace the generated ones, as in upstream's object spread
        for (k, v) in &custom_headers {
            headers.insert(
                HeaderName::from_bytes(k.as_bytes())?,
                HeaderValue::from_str(&common::js_display(v))?,
            );
        }
        let mut req = client.request(method.clone(), url.clone()).headers(headers);
        if let Some((b, _)) = &body {
            req = req.body(b.clone());
        }
        let res = req
            .send()
            .await
            .map_err(|e| fail(common::reqwest_error(&e, timeout), None))?;
        // one retry with a fresh token when an oauth2 request is rejected
        if res.status() == 401 && cfg_str(cfg, "authMethod") == Some("oauth2-cc") && !retried_oauth
        {
            retried_oauth = true;
            auth = Some(common::oauth_token(&ctx.http, m, true).await?);
            continue;
        }
        // NTLM: answer the server's challenge on the same connection
        if res.status() == 401
            && ntlm_negotiating
            && let Some(challenge) = ntlm_challenge(&res)
        {
            ntlm_negotiating = false;
            auth = Some(ntlm::authenticate(
                &ntlm::Credentials {
                    user: cfg_str(cfg, "basic_auth_user").unwrap_or(""),
                    password: cfg_str(cfg, "basic_auth_pass").unwrap_or(""),
                    domain: cfg_str(cfg, "authDomain").unwrap_or(""),
                    workstation: cfg_str(cfg, "authWorkstation").unwrap_or(""),
                },
                &challenge,
            )?);
            // reading the body to its end hands the connection back for the next request
            drain_body(res).await;
            continue;
        }
        break res;
    };

    let status = res.status();
    let ping = common::elapsed_ms(start);
    // upstream `saveResponseData`: what axios parsed, re-serialised when it was JSON
    let save_error = cfg.get("saveErrorResponse").is_none() || cfg_bool(cfg, "saveErrorResponse");
    let save_success = save_error && cfg_bool(cfg, "saveResponse");
    if !common::check_status_code(i64::from(status.as_u16()), &m.accepted_statuscodes) {
        let response = if save_error {
            read_body(res)
                .await
                .ok()
                .map(|(b, _)| common::keyword_haystack(&String::from_utf8_lossy(&b)))
        } else {
            None
        };
        return Err(fail(
            format!("Request failed with status code {}", status.as_u16()),
            response,
        ));
    }
    let msg = format!(
        "{} - {}",
        status.as_u16(),
        status.canonical_reason().unwrap_or("")
    );
    let (bytes, truncated) = read_body(res)
        .await
        .map_err(|e| fail(common::reqwest_error(&e, timeout), None))?;
    let body = String::from_utf8_lossy(&bytes).into_owned();
    Ok(HttpResponse {
        msg,
        saved: save_success.then(|| common::keyword_haystack(&body)),
        body,
        truncated,
        ping,
        tls: tls(),
        status: status.as_u16(),
    })
}

#[async_trait]
impl MonitorType for Http {
    fn id(&self) -> &'static str {
        "http"
    }
    fn name(&self) -> &'static str {
        "HTTP(s)"
    }
    fn common(&self) -> &'static [&'static str] {
        &["url"]
    }
    fn fields(&self) -> Vec<Field> {
        http_fields()
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let r = request(ctx).await?;
        let msg = r.msg.clone();
        Ok(r.up(msg))
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use ruptime_plugin::ruptime_core::Monitor;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Minimal HTTP/1.1 server: answers every request with the response `respond` builds from
    /// the raw request text. Returns the base URL.
    pub async fn serve(respond: impl Fn(&str) -> String + Send + Sync + 'static) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let respond = std::sync::Arc::new(respond);
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let respond = respond.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16384];
                    let n = sock.read(&mut buf).await.unwrap_or(0);
                    let req = String::from_utf8_lossy(&buf[..n]).to_string();
                    let _ = sock.write_all(respond(&req).as_bytes()).await;
                    let _ = sock.shutdown().await;
                });
            }
        });
        format!("http://{addr}")
    }

    pub fn response(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    pub fn ctx(kind: &str, url: &str, config: serde_json::Value) -> CheckContext {
        let monitor = Monitor {
            kind: kind.into(),
            url: Some(url.into()),
            timeout: 5.0,
            config: config.as_object().cloned().unwrap_or_default(),
            ..Default::default()
        };
        CheckContext {
            monitor,
            http: reqwest::Client::new(),
            proxy: None,
            docker_host: None,
            remote_browser: None,
            children: vec![],
            child_names: vec![],
            children_paused: 0,
            data_dir: String::new(),
            settings: Default::default(),
            state: None,
            last_heartbeat: None,
            now: chrono::Utc::now(),
        }
    }

    #[tokio::test]
    async fn body_is_capped() {
        let big = "x".repeat(MAX_BODY + 1000);
        let url = serve(move |_| response("200 OK", &big)).await;
        let r = request(&ctx("http", &url, serde_json::json!({})))
            .await
            .unwrap();
        assert_eq!(r.body.len(), MAX_BODY);
        assert!(r.truncated);
    }

    #[tokio::test]
    async fn up_with_status_message() {
        let url = serve(|_| response("200 OK", "hello")).await;
        let r = Http
            .check(&ctx("http", &url, serde_json::json!({})))
            .await
            .unwrap();
        assert_eq!(r.status, ruptime_plugin::ruptime_core::Status::Up);
        assert_eq!(r.msg, "200 - OK");
        assert!(r.ping.is_some());
        assert!(r.tls.is_none());
    }

    #[tokio::test]
    async fn rejects_unaccepted_status() {
        let url = serve(|_| response("404 Not Found", "")).await;
        let err = Http
            .check(&ctx("http", &url, serde_json::json!({})))
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "Request failed with status code 404");

        let mut c = ctx("http", &url, serde_json::json!({}));
        c.monitor.accepted_statuscodes = vec!["200-299".into(), "404".into()];
        assert_eq!(Http.check(&c).await.unwrap().msg, "404 - Not Found");
    }

    #[tokio::test]
    async fn sends_method_body_headers_and_auth() {
        let url = serve(|req| {
            let ok = req.starts_with("POST /path?ruptime_cachebuster=")
                && req.contains("content-type: application/json")
                && req.contains("authorization: Basic dXNlcjpwYXNz")
                && req.contains("x-custom: 1")
                && req.ends_with(r#"{"a":1}"#);
            if ok {
                response("200 OK", "")
            } else {
                response("400 Bad Request", "")
            }
        })
        .await;
        let cfg = serde_json::json!({
            "method": "post", "body": "{ \"a\": 1 }", "headers": "{\"X-Custom\": 1}",
            "authMethod": "basic", "basic_auth_user": "user", "basic_auth_pass": "pass", "cacheBust": true
        });
        let r = Http.check(&ctx("http", &format!("{url}/path"), cfg)).await;
        assert_eq!(
            r.map(|r| r.msg).map_err(|e| e.to_string()),
            Ok("200 - OK".to_string())
        );
    }

    #[tokio::test]
    async fn custom_headers_replace_generated_ones() {
        let url = serve(|req| {
            let lower = req.to_lowercase();
            let once = |h: &str| lower.matches(h).count() == 1;
            let ok = once("\r\naccept:")
                && once("\r\nauthorization:")
                && lower.contains("authorization: custom");
            if ok {
                response("200 OK", "")
            } else {
                response("400 Bad Request", "")
            }
        })
        .await;
        let cfg = serde_json::json!({
            "headers": "{\"Accept\": \"text/plain\", \"Authorization\": \"Custom\"}",
            "authMethod": "bearer", "bearer_token": "t"
        });
        assert_eq!(
            Http.check(&ctx("http", &url, cfg))
                .await
                .map(|r| r.msg)
                .map_err(|e| e.to_string()),
            Ok("200 - OK".into())
        );
    }

    #[tokio::test]
    async fn invalid_json_body() {
        let err = Http
            .check(&ctx(
                "http",
                "http://127.0.0.1:1",
                serde_json::json!({"body": "{x"}),
            ))
            .await
            .unwrap_err();
        assert!(
            err.to_string().starts_with("Your JSON body is invalid. "),
            "{err}"
        );
    }

    #[tokio::test]
    async fn redirects_follow_and_limit() {
        let url = serve(|req| {
            if req.starts_with("GET /final") {
                response("200 OK", "done")
            } else {
                "HTTP/1.1 302 Found\r\nLocation: /final\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
            }
        })
        .await;
        assert_eq!(
            Http.check(&ctx("http", &url, serde_json::json!({})))
                .await
                .unwrap()
                .msg,
            "200 - OK"
        );
        // maxredirects 0: the 302 itself is checked against the accepted codes
        let err = Http
            .check(&ctx("http", &url, serde_json::json!({"maxredirects": 0})))
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "Request failed with status code 302");

        let loop_url = serve(|_| {
            "HTTP/1.1 302 Found\r\nLocation: /again\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
        })
        .await;
        let err = Http
            .check(&ctx(
                "http",
                &loop_url,
                serde_json::json!({"maxredirects": 2}),
            ))
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "Maximum number of redirects exceeded");
    }

    #[tokio::test]
    async fn connection_refused_is_down() {
        assert!(
            Http.check(&ctx("http", "http://127.0.0.1:1", serde_json::json!({})))
                .await
                .is_err()
        );
    }

    /// HTTPS server for "localhost" presenting `chain`; answers every request with `status`.
    async fn serve_tls(
        chain: Vec<rustls::pki_types::CertificateDer<'static>>,
        key: &rcgen::KeyPair,
        status: &'static str,
    ) -> String {
        use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
        let der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der()));
        let config = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(chain, der)
        .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    if let Ok(mut tls) = acceptor.accept(sock).await {
                        let mut buf = vec![0u8; 4096];
                        let _ = tls.read(&mut buf).await;
                        let _ = tls.write_all(response(status, "secure").as_bytes()).await;
                        let _ = tls.shutdown().await;
                    }
                });
            }
        });
        format!("https://localhost:{port}")
    }

    #[tokio::test]
    async fn tls_certificate_info() {
        let key = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let chain = vec![key.cert.der().clone()];
        let url = serve_tls(chain.clone(), &key.signing_key, "200 OK").await;
        // self-signed: rejected unless TLS errors are ignored, and then nothing is reported
        let err = Http
            .check(&ctx("http", &url, serde_json::json!({})))
            .await
            .unwrap_err();
        assert_eq!(err.downcast_ref::<CheckFailure>().unwrap().tls, None);

        let mut c = ctx("http", &url, serde_json::json!({}));
        c.monitor.ignore_tls = true;
        let r = Http.check(&c).await.unwrap();
        let tls = r.tls.unwrap();
        // ignoring errors does not make the certificate valid
        assert!(!tls.valid);
        assert!(tls.days_remaining.unwrap() > 300);
        assert!(tls.subject.as_deref().unwrap().contains("rcgen"));
        assert_eq!(tls.chain.len(), 1);
        let leaf = &tls.chain[0];
        assert_eq!(leaf.cert_type, "self-signed");
        assert_eq!(leaf.subject_alt_names, vec!["localhost".to_string()]);
        assert!(leaf.valid_from.unwrap() < leaf.valid_to.unwrap());
        let fp = tls.fingerprint256.unwrap();
        assert_eq!(leaf.fingerprint256.as_deref(), Some(fp.as_str()));
        assert_eq!(fp.len(), 95);
        assert!(
            fp.split(':')
                .all(|b| b.len() == 2 && b.chars().all(|c| matches!(c, '0'..='9' | 'A'..='F')))
        );

        // a DOWN check still reports the certificate
        let url = serve_tls(chain, &key.signing_key, "500 Internal Server Error").await;
        c.monitor.url = Some(url);
        let err = Http.check(&c).await.unwrap_err();
        let failure = err.downcast_ref::<CheckFailure>().unwrap();
        assert_eq!(failure.msg, "Request failed with status code 500");
        assert_eq!(failure.tls.as_ref().unwrap().chain.len(), 1);
    }

    #[tokio::test]
    async fn tls_chain_verified_against_a_private_ca() {
        use rcgen::{BasicConstraints, CertificateParams, IsCa, Issuer, KeyPair};
        let ca_key = KeyPair::generate().unwrap();
        let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
        ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        ca_params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "test root");
        let ca = ca_params.self_signed(&ca_key).unwrap();
        let leaf_key = KeyPair::generate().unwrap();
        let mut leaf_params = CertificateParams::new(vec!["localhost".to_string()]).unwrap();
        leaf_params
            .distinguished_name
            .push(rcgen::DnType::CommonName, "localhost");
        leaf_params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        let leaf = leaf_params
            .signed_by(&leaf_key, &Issuer::from_params(&ca_params, &ca_key))
            .unwrap();
        let url = serve_tls(
            vec![leaf.der().clone(), ca.der().clone()],
            &leaf_key,
            "200 OK",
        )
        .await;

        // unknown CA
        assert!(
            Http.check(&ctx("http", &url, serde_json::json!({})))
                .await
                .is_err()
        );
        // ignoring TLS errors still reports that the chain did not verify
        let mut c = ctx("http", &url, serde_json::json!({}));
        c.monitor.ignore_tls = true;
        assert!(!Http.check(&c).await.unwrap().tls.unwrap().valid);
        // trusted CA: valid, with ignore_tls on or off
        let cfg = serde_json::json!({"authMethod": "mtls", "tlsCa": ca.pem()});
        for ignore_tls in [false, true] {
            let mut c = ctx("http", &url, cfg.clone());
            c.monitor.ignore_tls = ignore_tls;
            let tls = Http.check(&c).await.unwrap().tls.unwrap();
            assert!(tls.valid, "ignore_tls {ignore_tls}");
            let types: Vec<&str> = tls.chain.iter().map(|c| c.cert_type.as_str()).collect();
            assert_eq!(types, ["server", "root CA"]);
            assert!(
                tls.chain[1]
                    .subject
                    .as_deref()
                    .unwrap()
                    .contains("test root")
            );
        }
    }

    #[tokio::test]
    async fn saves_response_bodies() {
        let url =
            serve(|_| response("500 Internal Server Error", "{ \"error\" : \"boom\" }")).await;
        let response_of =
            |e: anyhow::Error| e.downcast_ref::<CheckFailure>().unwrap().response.clone();
        // saveErrorResponse defaults to on; JSON is stored the way axios re-serialises it
        let err = Http
            .check(&ctx("http", &url, serde_json::json!({})))
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "Request failed with status code 500");
        assert_eq!(response_of(err).as_deref(), Some(r#"{"error":"boom"}"#));
        let cfg = serde_json::json!({"saveErrorResponse": false});
        let err = Http.check(&ctx("http", &url, cfg)).await.unwrap_err();
        assert_eq!(response_of(err), None);

        let url = serve(|_| response("200 OK", "hello")).await;
        let saved = |cfg: serde_json::Value| {
            let c = ctx("http", &url, cfg);
            async move { Http.check(&c).await.unwrap().response }
        };
        assert_eq!(saved(serde_json::json!({})).await, None);
        assert_eq!(
            saved(serde_json::json!({"saveResponse": true}))
                .await
                .as_deref(),
            Some("hello")
        );
        // upstream stores a success body only while saveErrorResponse is on too
        let both_off = serde_json::json!({"saveResponse": true, "saveErrorResponse": false});
        assert_eq!(saved(both_off).await, None);
    }

    #[tokio::test]
    async fn cookies_are_kept_across_redirects() {
        let url = serve(|req| {
            if req.starts_with("GET /final") {
                let status = if req.to_lowercase().contains("cookie: sid=abc") {
                    "200 OK"
                } else {
                    "403 Forbidden"
                };
                response(status, "")
            } else {
                "HTTP/1.1 302 Found\r\nLocation: /final\r\nSet-Cookie: sid=abc; Path=/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()
            }
        })
        .await;
        let r = Http.check(&ctx("http", &url, serde_json::json!({}))).await;
        assert_eq!(
            r.map(|r| r.msg).map_err(|e| e.to_string()),
            Ok("200 - OK".to_string())
        );
    }

    #[tokio::test]
    async fn inactive_proxy_is_not_used() {
        use ruptime_plugin::ruptime_core::Proxy;
        let url = serve(|_| response("200 OK", "")).await;
        let mut c = ctx("http", &url, serde_json::json!({}));
        let dead = Proxy {
            protocol: "http".into(),
            host: "127.0.0.1".into(),
            port: 1,
            ..Default::default()
        };
        c.proxy = Some(Proxy {
            active: false,
            ..dead.clone()
        });
        assert_eq!(Http.check(&c).await.unwrap().msg, "200 - OK");
        c.proxy = Some(Proxy {
            active: true,
            ..dead
        });
        assert!(Http.check(&c).await.is_err());
    }

    /// Server that wants NTLM: 401 + challenge for a Type 1 message, 200 for a Type 3 message
    /// that answers that challenge on the same connection with the credentials user/DOM/secret.
    async fn serve_ntlm() -> String {
        use crate::ntlm::tests::{
            challenge_message, parse_authenticate, response_matches, target_info,
        };
        const CHALLENGE: [u8; 8] = [1, 2, 3, 4, 5, 6, 7, 8];
        let utf16 = |s: &str| {
            s.encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect::<Vec<u8>>()
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut challenged = false;
                    loop {
                        let mut req = String::new();
                        let mut buf = [0u8; 4096];
                        while !req.contains("\r\n\r\n") {
                            match sock.read(&mut buf).await {
                                Ok(n) if n > 0 => req += &String::from_utf8_lossy(&buf[..n]),
                                _ => return,
                            }
                        }
                        let auth = req
                            .lines()
                            .find_map(|l| l.strip_prefix("authorization: "))
                            .unwrap_or("");
                        let authenticated = challenged
                            && parse_authenticate(auth).is_some_and(
                                |[_, nt, domain, user, workstation]| {
                                    let creds = ntlm::Credentials {
                                        user: "user",
                                        password: "secret",
                                        domain: "DOM",
                                        workstation: "",
                                    };
                                    response_matches(&creds, &CHALLENGE, &nt)
                                        && domain == utf16("DOM")
                                        && user == utf16("user")
                                        && workstation == utf16("WS1")
                                },
                            );
                        let reply = if authenticated {
                            response("200 OK", "welcome")
                        } else if auth == ntlm::negotiate() {
                            challenged = true;
                            format!(
                                "HTTP/1.1 401 Unauthorized\r\nWWW-Authenticate: NTLM {}\r\nContent-Length: 6\r\n\r\ndenied",
                                challenge_message(CHALLENGE, &target_info())
                            )
                        } else {
                            response("401 Unauthorized", "")
                        };
                        if sock.write_all(reply.as_bytes()).await.is_err() || authenticated {
                            return;
                        }
                    }
                });
            }
        });
        format!("http://{addr}")
    }

    #[tokio::test]
    async fn ntlm_authentication() {
        let url = serve_ntlm().await;
        let cfg = |pass: &str| {
            serde_json::json!({"authMethod": "ntlm", "basic_auth_user": "user", "basic_auth_pass": pass,
                               "authDomain": "DOM", "authWorkstation": "WS1"})
        };
        let r = Http.check(&ctx("http", &url, cfg("secret"))).await;
        assert_eq!(
            r.map(|r| r.msg).map_err(|e| e.to_string()),
            Ok("200 - OK".to_string())
        );
        let err = Http
            .check(&ctx("http", &url, cfg("wrong")))
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "Request failed with status code 401");
    }

    /// Same handshake against an independent NTLM acceptor (pyspnego); see tests/ntlm_server.py.
    #[tokio::test]
    #[ignore = "needs the ruptime-test-ntlm container (tests/ntlm_server.py)"]
    async fn ntlm_against_pyspnego() {
        let url = std::env::var("RUPTIME_TEST_NTLM").unwrap_or("http://127.0.0.1:58080".into());
        let cfg = |pass: &str| {
            serde_json::json!({"authMethod": "ntlm", "basic_auth_user": "user", "basic_auth_pass": pass,
                               "authDomain": "DOM", "authWorkstation": "WS1"})
        };
        let r = Http.check(&ctx("http", &url, cfg("secret"))).await;
        assert_eq!(
            r.map(|r| r.msg).map_err(|e| e.to_string()),
            Ok("200 - OK".to_string())
        );
        let err = Http
            .check(&ctx("http", &url, cfg("wrong")))
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), "Request failed with status code 401");
    }

    #[test]
    fn cache_buster_is_base36() {
        assert!(cache_buster().chars().all(|c| c.is_ascii_alphanumeric()));
    }
}
