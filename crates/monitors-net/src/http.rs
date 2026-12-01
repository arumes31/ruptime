//! Monitor type `http` and the request shared with `keyword` / `json-query`.
//! Upstream: `server/model/monitor.js` `beat()` (http branch), `makeAxiosRequest`.
use std::time::{Duration, Instant};

use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType, TlsInfo};
use reqwest::redirect;
use serde_json::Value;

use crate::common::{self, cfg_bool, cfg_num, cfg_str};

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
        Field::bool("cacheBust", "Cache Buster")
            .default_value(false)
            .help(
                "Add a random query parameter (uptime_kuma_cachebuster) to avoid cached responses.",
            ),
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
}

fn build_client(ctx: &CheckContext, timeout: Duration) -> anyhow::Result<reqwest::Client> {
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
    let mut b = reqwest::Client::builder()
        .user_agent(common::USER_AGENT)
        .timeout(timeout)
        .redirect(policy)
        .tls_info(true)
        .danger_accept_invalid_certs(m.ignore_tls);
    if let Some(p) = &ctx.proxy {
        b = b.proxy(common::reqwest_proxy(p)?);
    }
    b = common::apply_ip_family(b, cfg);
    if cfg_str(cfg, "authMethod") == Some("mtls") {
        b = common::apply_mtls(b, cfg)?;
    }
    Ok(b.build()?)
}

/// Body + content type per `httpBodyEncoding`.
fn body(cfg: &kuma_plugin::kuma_core::JsonMap) -> anyhow::Result<Option<(String, &'static str)>> {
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

/// The http/keyword/json-query request. `Err` carries the upstream DOWN message.
pub async fn request(ctx: &CheckContext) -> anyhow::Result<HttpResponse> {
    let m = &ctx.monitor;
    let cfg = &m.config;
    if cfg_str(cfg, "authMethod") == Some("ntlm") {
        // shortcut: no pure-Rust NTLM for reqwest, so the form no longer offers it; imported
        // monitors that still use it get this message (switch them to another auth method).
        anyhow::bail!("NTLM authentication is not supported; choose another authentication method");
    }
    let url_str = m
        .url
        .as_deref()
        .filter(|u| !u.is_empty())
        .ok_or_else(|| anyhow::anyhow!("URL is required"))?;
    let mut url = url::Url::parse(url_str).map_err(|e| anyhow::anyhow!("Invalid URL: {e}"))?;
    let timeout = common::timeout(m);
    let start = Instant::now();

    let mut auth = common::auth_header(&ctx.http, m).await?;
    let body = body(cfg)?;
    let custom_headers: serde_json::Map<String, Value> = match cfg_str(cfg, "headers") {
        Some(h) => serde_json::from_str(h)
            .map_err(|e| anyhow::anyhow!("Headers are not valid JSON: {e}"))?,
        None => Default::default(),
    };
    if cfg_bool(cfg, "cacheBust") {
        url.query_pairs_mut()
            .append_pair("uptime_kuma_cachebuster", &cache_buster());
    }
    let method = reqwest::Method::from_bytes(
        cfg_str(cfg, "method")
            .unwrap_or("GET")
            .to_uppercase()
            .as_bytes(),
    )?;
    let client = build_client(ctx, timeout)?;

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
            .map_err(|e| anyhow::anyhow!(common::reqwest_error(&e, timeout)))?;
        // one retry with a fresh token when an oauth2 request is rejected
        if res.status() == 401 && cfg_str(cfg, "authMethod") == Some("oauth2-cc") && !retried_oauth
        {
            retried_oauth = true;
            auth = Some(common::oauth_token(&ctx.http, m, true).await?);
            continue;
        }
        break res;
    };

    let status = res.status();
    let ping = common::elapsed_ms(start);
    let tls = res
        .extensions()
        .get::<reqwest::tls::TlsInfo>()
        .and_then(|t| t.peer_certificate())
        // With ignore_tls the handshake did not verify anything, so the cert is not reported valid.
        .and_then(|der| common::tls_info_from_der(der, !m.ignore_tls, ctx.now));
    if !common::check_status_code(i64::from(status.as_u16()), &m.accepted_statuscodes) {
        anyhow::bail!("Request failed with status code {}", status.as_u16());
    }
    let msg = format!(
        "{} - {}",
        status.as_u16(),
        status.canonical_reason().unwrap_or("")
    );
    let bytes = res
        .bytes()
        .await
        .map_err(|e| anyhow::anyhow!(common::reqwest_error(&e, timeout)))?;
    Ok(HttpResponse {
        msg,
        body: String::from_utf8_lossy(&bytes).into_owned(),
        ping,
        tls,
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
        Ok(CheckResult {
            tls: r.tls,
            ..CheckResult::up(r.msg, Some(r.ping))
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use kuma_plugin::kuma_core::Monitor;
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
            settings: Default::default(),
            state: None,
            last_heartbeat: None,
            now: chrono::Utc::now(),
        }
    }

    #[tokio::test]
    async fn up_with_status_message() {
        let url = serve(|_| response("200 OK", "hello")).await;
        let r = Http
            .check(&ctx("http", &url, serde_json::json!({})))
            .await
            .unwrap();
        assert_eq!(r.status, kuma_plugin::kuma_core::Status::Up);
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
            let ok = req.starts_with("POST /path?uptime_kuma_cachebuster=")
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

    /// HTTPS server with a fresh self-signed certificate for "localhost".
    async fn serve_tls() -> String {
        use rustls::pki_types::{PrivateKeyDer, PrivatePkcs8KeyDer};
        let key = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let der = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.signing_key.serialize_der()));
        let config = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(
            rustls::crypto::aws_lc_rs::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![key.cert.der().clone()], der)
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
                        let _ = tls.write_all(response("200 OK", "secure").as_bytes()).await;
                        let _ = tls.shutdown().await;
                    }
                });
            }
        });
        format!("https://localhost:{port}")
    }

    #[tokio::test]
    async fn tls_certificate_info() {
        let url = serve_tls().await;
        // self-signed: rejected unless TLS errors are ignored
        assert!(
            Http.check(&ctx("http", &url, serde_json::json!({})))
                .await
                .is_err()
        );
        let mut c = ctx("http", &url, serde_json::json!({}));
        c.monitor.ignore_tls = true;
        let r = Http.check(&c).await.unwrap();
        let tls = r.tls.unwrap();
        assert!(!tls.valid);
        assert!(tls.days_remaining.unwrap() > 300);
        assert!(tls.subject.unwrap().contains("rcgen"));
    }

    #[test]
    fn cache_buster_is_base36() {
        assert!(cache_buster().chars().all(|c| c.is_ascii_alphanumeric()));
    }
}
