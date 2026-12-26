//! Helpers shared by several monitor types: config accessors, status code ranges, auth headers,
//! OAuth2 client credentials, the per-check HTTP client and TLS certificate reading.
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use std::time::Duration;

use base64::Engine;
use chrono::{DateTime, Utc};
use ruptime_plugin::TlsInfo;
use ruptime_plugin::ruptime_core::{CertInfo, Field, JsonMap, Monitor, Proxy};
use serde_json::Value;

pub use ruptime_plugin::notify_util::USER_AGENT;

// ---------- config accessors (values may arrive as strings, numbers or bools) ----------

/// Non-empty string value.
pub fn cfg_str<'a>(cfg: &'a JsonMap, key: &str) -> Option<&'a str> {
    cfg.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

pub use ruptime_plugin::notify_util::cfg_flag as cfg_bool;

pub fn cfg_num(cfg: &JsonMap, key: &str) -> Option<f64> {
    match cfg.get(key) {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    }
}

/// JS truthiness of a number setting, as in `monitor.x || default`.
pub fn cfg_num_or(cfg: &JsonMap, key: &str, default: f64) -> f64 {
    cfg_num(cfg, key)
        .filter(|v| *v != 0.0 && !v.is_nan())
        .unwrap_or(default)
}

/// Monitor timeout; upstream patches a missing/zero timeout to 80% of the interval.
pub fn timeout(m: &Monitor) -> Duration {
    let secs = if m.timeout > 0.0 {
        m.timeout
    } else {
        f64::from(m.interval.max(1)) * 0.8
    };
    Duration::from_secs_f64(secs)
}

pub fn elapsed_ms(start: std::time::Instant) -> f64 {
    start.elapsed().as_millis() as f64
}

/// Required `hostname` column.
pub fn hostname(m: &Monitor) -> anyhow::Result<&str> {
    m.hostname
        .as_deref()
        .map(str::trim)
        .filter(|h| !h.is_empty())
        .ok_or_else(|| anyhow::anyhow!("Hostname is required"))
}

/// Hosts are passed as arguments to external commands; refuse anything that looks like an option.
pub fn safe_cli_host(host: &str) -> anyhow::Result<&str> {
    if host.starts_with('-') || host.chars().any(|c| c.is_whitespace() || c.is_control()) {
        anyhow::bail!("Invalid hostname: {host}");
    }
    Ok(host)
}

// ---------- strings ----------

/// JS `parseInt`: leading integer of a string, `None` for NaN.
fn parse_int(s: &str) -> Option<i64> {
    let s = s.trim_start();
    let (neg, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    let v: i64 = digits[..end].parse().ok()?;
    Some(if neg { -v } else { v })
}

/// Upstream `checkStatusCode`: "200", "200-299" ranges.
pub fn check_status_code(status: i64, accepted: &[String]) -> bool {
    accepted.iter().any(|range| {
        let parts: Vec<Option<i64>> = range.split('-').map(parse_int).collect();
        match parts.as_slice() {
            [Some(one)] => status == *one,
            [Some(lo), Some(hi)] => status >= *lo && status <= *hi,
            _ => false,
        }
    })
}

/// First `keep` characters plus `suffix` when longer than `max` characters (never splits a char).
pub fn truncate(s: &str, max: usize, keep: usize, suffix: &str) -> String {
    if s.chars().count() > max {
        s.chars().take(keep).collect::<String>() + suffix
    } else {
        s.to_string()
    }
}

/// JS `String(number)` for the common cases (integers without ".0").
pub fn js_number(n: f64) -> String {
    if n.fract() == 0.0 && n.abs() < 1e21 {
        format!("{n:.0}")
    } else {
        n.to_string()
    }
}

/// JS template-literal rendering of a JSON value: strings raw, everything else as JSON.
pub fn js_display(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => n.as_f64().map(js_number).unwrap_or_else(|| n.to_string()),
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Array(_) | Value::Object(_) => js_stringify(v),
    }
}

/// `JSON.stringify` (compact, numbers in JS form).
pub fn js_stringify(v: &Value) -> String {
    match v {
        Value::Number(n) => n.as_f64().map(js_number).unwrap_or_else(|| n.to_string()),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(js_stringify).collect::<Vec<_>>().join(",")
        ),
        Value::Object(map) => format!(
            "{{{}}}",
            map.iter()
                .map(|(k, v)| format!("{}:{}", Value::String(k.clone()), js_stringify(v)))
                .collect::<Vec<_>>()
                .join(",")
        ),
        other => other.to_string(),
    }
}

/// Keyword search over a response body as upstream does it: axios has already parsed a JSON body,
/// so the keyword is searched in its compact re-serialisation.
pub fn keyword_haystack(body: &str) -> String {
    match serde_json::from_str::<Value>(body) {
        Ok(Value::String(s)) => s,
        Ok(v) => js_stringify(&v),
        Err(_) => body.to_string(),
    }
}

/// Strip tags/whitespace and cut to 50 characters, for "keyword not found in [...]" messages.
pub fn keyword_excerpt(data: &str) -> String {
    static TAGS: LazyLock<regex::Regex> = LazyLock::new(|| {
        regex::Regex::new(r"<[^>]*>?|[\n\r]|\s+").unwrap_or_else(|_| unreachable!("static regex"))
    });
    let cleaned = TAGS.replace_all(data, " ");
    truncate(cleaned.trim(), 50, 47, "...")
}

// ---------- shared form fields ----------

pub fn http_method_field() -> Field {
    Field::select(
        "method",
        "Method",
        &[
            ("GET", "GET"),
            ("POST", "POST"),
            ("PUT", "PUT"),
            ("PATCH", "PATCH"),
            ("DELETE", "DELETE"),
            ("HEAD", "HEAD"),
            ("OPTIONS", "OPTIONS"),
        ],
    )
    .default_value("GET")
}

pub fn headers_field() -> Field {
    Field::json("headers", "Headers").placeholder("{\n    \"HeaderName\": \"HeaderValue\"\n}")
}

/// Auth fields shared by http-like types; `methods` lists the offered `authMethod` values.
pub fn auth_fields(methods: &[(&str, &str)]) -> Vec<Field> {
    let mut f = vec![
        Field::select("authMethod", "Authentication Method", methods).default_value(""),
        Field::text("basic_auth_user", "Username").show_when("authMethod", &["basic", "ntlm"]),
        Field::password("basic_auth_pass", "Password").show_when("authMethod", &["basic", "ntlm"]),
        Field::password("bearer_token", "Bearer Token").show_when("authMethod", &["bearer"]),
        Field::select(
            "oauth_auth_method",
            "Authentication Method",
            &[
                ("client_secret_basic", "Authorization Header"),
                ("client_secret_post", "Form Data Body"),
            ],
        )
        .default_value("client_secret_basic")
        .show_when("authMethod", &["oauth2-cc"]),
        Field::url("oauth_token_url", "OAuth Token URL").show_when("authMethod", &["oauth2-cc"]),
        Field::text("oauth_client_id", "Client ID").show_when("authMethod", &["oauth2-cc"]),
        Field::password("oauth_client_secret", "Client Secret")
            .show_when("authMethod", &["oauth2-cc"]),
        Field::text("oauth_scopes", "OAuth Scope").show_when("authMethod", &["oauth2-cc"]),
        Field::text("oauth_audience", "OAuth Audience").show_when("authMethod", &["oauth2-cc"]),
    ];
    if methods.iter().any(|(v, _)| *v == "ntlm") {
        f.extend([
            Field::text("authDomain", "Domain").show_when("authMethod", &["ntlm"]),
            Field::text("authWorkstation", "Workstation").show_when("authMethod", &["ntlm"]),
        ]);
    }
    if methods.iter().any(|(v, _)| *v == "mtls") {
        f.extend([
            Field::textarea("tlsCert", "Cert")
                .help("PEM")
                .show_when("authMethod", &["mtls"]),
            Field::textarea("tlsKey", "Key")
                .help("PEM")
                .show_when("authMethod", &["mtls"]),
            Field::textarea("tlsCa", "CA")
                .help("PEM")
                .show_when("authMethod", &["mtls"]),
        ]);
    }
    f
}

pub const HTTP_AUTH_METHODS: &[(&str, &str)] = &[
    ("", "None"),
    ("basic", "HTTP Basic Auth"),
    ("bearer", "Bearer Token"),
    ("oauth2-cc", "OAuth2: Client Credentials"),
    ("ntlm", "NTLM"),
    ("mtls", "mTLS"),
];

pub fn ip_family_field() -> Field {
    Field::select(
        "ipFamily",
        "IP Family",
        &[("", "Auto Select"), ("ipv4", "IPv4"), ("ipv6", "IPv6")],
    )
    .default_value("")
}

// ---------- auth headers ----------

pub fn basic_auth(user: Option<&str>, pass: Option<&str>) -> String {
    let raw = format!("{}:{}", user.unwrap_or(""), pass.unwrap_or(""));
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(raw)
    )
}

/// `Authorization` header for basic/bearer/oauth2-cc auth (`None` for other methods).
pub async fn auth_header(
    ctx_http: &reqwest::Client,
    m: &Monitor,
) -> anyhow::Result<Option<String>> {
    let cfg = &m.config;
    Ok(match cfg_str(cfg, "authMethod") {
        Some("basic") => Some(basic_auth(
            cfg_str(cfg, "basic_auth_user"),
            cfg_str(cfg, "basic_auth_pass"),
        )),
        Some("bearer") => Some(format!(
            "Bearer {}",
            cfg_str(cfg, "bearer_token").unwrap_or("")
        )),
        Some("oauth2-cc") => Some(
            oauth_token(ctx_http, m, false)
                .await
                .map_err(|e| anyhow::anyhow!("The oauth config is invalid. {e}"))?,
        ),
        _ => None,
    })
}

struct CachedToken {
    header: String,
    expires_at: Option<DateTime<Utc>>,
}

/// Tokens are cached per monitor and OAuth settings, like upstream caches them on the monitor object.
static TOKENS: LazyLock<Mutex<HashMap<String, CachedToken>>> = LazyLock::new(Default::default);

/// OAuth2 client-credentials grant; returns the `Authorization` header value ("<token_type> <token>").
pub async fn oauth_token(
    http: &reqwest::Client,
    m: &Monitor,
    force: bool,
) -> anyhow::Result<String> {
    let cfg = &m.config;
    let url = cfg_str(cfg, "oauth_token_url")
        .ok_or_else(|| anyhow::anyhow!("OAuth Token URL is required"))?;
    let client_id = cfg_str(cfg, "oauth_client_id").unwrap_or("");
    let secret = cfg_str(cfg, "oauth_client_secret").unwrap_or("");
    let scope = cfg_str(cfg, "oauth_scopes");
    let audience = cfg_str(cfg, "oauth_audience");
    // the secret is part of the identity (hashed, in memory only) so changed credentials refetch
    let mut h = std::hash::DefaultHasher::new();
    std::hash::Hash::hash(&(secret, cfg_str(cfg, "oauth_auth_method")), &mut h);
    let key = format!(
        "{}|{url}|{client_id}|{}|{}|{:x}",
        m.id,
        scope.unwrap_or(""),
        audience.unwrap_or(""),
        std::hash::Hasher::finish(&h)
    );
    if !force
        && let Ok(cache) = TOKENS.lock()
        && let Some(t) = cache
            .get(&key)
            .filter(|t| t.expires_at.is_none_or(|e| e > Utc::now()))
    {
        return Ok(t.header.clone());
    }

    let mut form: Vec<(&str, &str)> = vec![("grant_type", "client_credentials")];
    if let Some(s) = scope {
        form.push(("scope", s));
    }
    if let Some(a) = audience {
        form.push(("audience", a));
    }
    let mut req = http.post(url).timeout(Duration::from_secs(10));
    if cfg_str(cfg, "oauth_auth_method") == Some("client_secret_post") {
        form.push(("client_id", client_id));
        form.push(("client_secret", secret));
    } else {
        let enc = |s: &str| url::form_urlencoded::byte_serialize(s.as_bytes()).collect::<String>();
        req = req.header(
            "Authorization",
            basic_auth(Some(&enc(client_id)), Some(&enc(secret))),
        );
    }
    let res = req.form(&form).send().await?;
    let status = res.status();
    let body: Value = res.json().await.unwrap_or(Value::Null);
    if !status.is_success() {
        let err = body
            .get("error_description")
            .or_else(|| body.get("error"))
            .map(js_display);
        anyhow::bail!(
            "{}",
            err.unwrap_or_else(|| format!("expected 200 OK, got: {status}"))
        );
    }
    let token = body
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("access_token missing"))?;
    let token_type = body
        .get("token_type")
        .and_then(Value::as_str)
        .unwrap_or("Bearer");
    let expires_at = body
        .get("expires_in")
        .and_then(Value::as_i64)
        // the server picks this number, and chrono panics when it is out of range
        .map(|s| Utc::now() + chrono::Duration::seconds(s.clamp(0, 365 * 86_400)));
    let header = format!("{token_type} {token}");
    if let Ok(mut cache) = TOKENS.lock() {
        cache.insert(
            key,
            CachedToken {
                header: header.clone(),
                expires_at,
            },
        );
    }
    Ok(header)
}

// ---------- per-check HTTP client ----------

pub fn reqwest_proxy(p: &Proxy) -> anyhow::Result<reqwest::Proxy> {
    // upstream (socks-proxy-agent) treats "socks" as SOCKS5 with remote DNS
    let scheme = if p.protocol == "socks" {
        "socks5h"
    } else {
        p.protocol.as_str()
    };
    let mut proxy = reqwest::Proxy::all(format!("{scheme}://{}:{}", p.host, p.port))?;
    if p.auth {
        // On Proxy::all this sets the URL userinfo, which reqwest also uses for SOCKS5 auth.
        proxy = proxy.basic_auth(
            p.username.as_deref().unwrap_or(""),
            p.password.as_deref().unwrap_or(""),
        );
    }
    Ok(proxy)
}

/// Bind to the unspecified address of a family to force IPv4/IPv6 (`ipFamily`).
pub fn apply_ip_family(b: reqwest::ClientBuilder, cfg: &JsonMap) -> reqwest::ClientBuilder {
    match cfg_str(cfg, "ipFamily") {
        Some("ipv4") => b.local_address(std::net::IpAddr::from([0u8, 0, 0, 0])),
        Some("ipv6") => b.local_address(std::net::IpAddr::from([0u16; 8])),
        _ => b,
    }
}

/// Human-readable reqwest error, close to the axios messages upstream shows.
pub fn reqwest_error(e: &reqwest::Error, timeout: Duration) -> String {
    if e.is_timeout() {
        return format!("timeout of {}ms exceeded", timeout.as_millis());
    }
    if e.is_redirect() {
        return "Maximum number of redirects exceeded".into();
    }
    let mut msg = e.to_string();
    let mut src = std::error::Error::source(e);
    while let Some(s) = src {
        msg = s.to_string();
        src = s.source();
    }
    msg
}

// ---------- TLS certificate ----------

fn provider() -> std::sync::Arc<rustls::crypto::CryptoProvider> {
    std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider())
}

/// rustls client config with webpki roots and an explicit aws-lc-rs provider (the provider
/// reqwest already uses), so no process-wide default provider is needed.
pub fn tls_client_config() -> anyhow::Result<rustls::ClientConfig> {
    tls_config_for(&JsonMap::new(), false)
}

/// Client config honouring `ignore_tls` and the mTLS PEM settings (`tlsCert`, `tlsKey`, `tlsCa`).
pub fn tls_config_for(cfg: &JsonMap, ignore_tls: bool) -> anyhow::Result<rustls::ClientConfig> {
    use rustls::pki_types::CertificateDer;
    use rustls::pki_types::pem::PemObject;
    let mut roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    if let Some(ca) = cfg_str(cfg, "tlsCa") {
        for c in CertificateDer::pem_slice_iter(ca.as_bytes()) {
            roots.add(c?)?;
        }
    }
    let builder = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()?;
    let builder = if ignore_tls {
        builder
            .dangerous()
            .with_custom_certificate_verifier(std::sync::Arc::new(NoVerify(provider())))
    } else {
        builder.with_root_certificates(roots)
    };
    with_client_auth(builder, cfg)
}

/// Client certificate from the mTLS PEM settings (`tlsCert`, `tlsKey`), if both are set.
fn with_client_auth(
    builder: rustls::ConfigBuilder<rustls::ClientConfig, rustls::client::WantsClientCert>,
    cfg: &JsonMap,
) -> anyhow::Result<rustls::ClientConfig> {
    use rustls::pki_types::pem::PemObject;
    use rustls::pki_types::{CertificateDer, PrivateKeyDer};
    Ok(match (cfg_str(cfg, "tlsCert"), cfg_str(cfg, "tlsKey")) {
        (Some(cert), Some(key)) => {
            let chain =
                CertificateDer::pem_slice_iter(cert.as_bytes()).collect::<Result<Vec<_>, _>>()?;
            builder.with_client_auth_cert(chain, PrivateKeyDer::from_pem_slice(key.as_bytes())?)?
        }
        _ => builder.with_no_client_auth(),
    })
}

/// What `ChainRecorder` saw in the handshake with the monitored host.
#[derive(Debug)]
struct SeenChain {
    /// DER certificates as presented, leaf first.
    certs: Vec<Vec<u8>>,
    verified: bool,
}

/// Certificate verifier for the http check: verifies with the platform verifier (what reqwest
/// uses by default), remembers the chain `host` presented and whether it verified, and lets an
/// invalid chain through only when `ignore_tls` is on.
#[derive(Debug)]
pub struct ChainRecorder {
    inner: std::sync::Arc<rustls_platform_verifier::Verifier>,
    host: String,
    ignore_tls: bool,
    seen: Mutex<Option<SeenChain>>,
}

impl ChainRecorder {
    /// TLS info of the first handshake with the host; `None` when there was none.
    pub fn tls_info(&self, now: DateTime<Utc>) -> Option<TlsInfo> {
        let seen = self.seen.lock().ok()?;
        let seen = seen.as_ref()?;
        tls_info_from_chain(&seen.certs, seen.verified, now)
    }
}

impl rustls::client::danger::ServerCertVerifier for ChainRecorder {
    fn verify_server_cert(
        &self,
        end_entity: &rustls::pki_types::CertificateDer<'_>,
        intermediates: &[rustls::pki_types::CertificateDer<'_>],
        server_name: &rustls::pki_types::ServerName<'_>,
        ocsp: &[u8],
        now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        let res = self
            .inner
            .verify_server_cert(end_entity, intermediates, server_name, ocsp, now);
        // other names are an https proxy or a redirect target; upstream reads the first socket
        if server_name.to_str().eq_ignore_ascii_case(&self.host)
            && let Ok(mut seen) = self.seen.lock()
            && seen.is_none()
        {
            *seen = Some(SeenChain {
                certs: std::iter::once(end_entity)
                    .chain(intermediates)
                    .map(|c| c.to_vec())
                    .collect(),
                verified: res.is_ok(),
            });
        }
        if self.ignore_tls {
            Ok(rustls::client::danger::ServerCertVerified::assertion())
        } else {
            res
        }
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// rustls config for the http check of `host` plus the recorder that reports its certificate
/// chain. `cfg` supplies the mTLS PEM settings (pass an empty map when mTLS is off).
pub fn recording_tls_config(
    cfg: &JsonMap,
    host: &str,
    ignore_tls: bool,
) -> anyhow::Result<(rustls::ClientConfig, std::sync::Arc<ChainRecorder>)> {
    use rustls::pki_types::CertificateDer;
    use rustls::pki_types::pem::PemObject;
    // The platform verifier loads the system roots on first use: share one across checks without a
    // custom CA instead of reading the CA bundle on every check.
    static SHARED: std::sync::OnceLock<std::sync::Arc<rustls_platform_verifier::Verifier>> =
        std::sync::OnceLock::new();
    let inner = match cfg_str(cfg, "tlsCa") {
        Some(ca) => {
            let extra =
                CertificateDer::pem_slice_iter(ca.as_bytes()).collect::<Result<Vec<_>, _>>()?;
            std::sync::Arc::new(rustls_platform_verifier::Verifier::new_with_extra_roots(
                extra,
                provider(),
            )?)
        }
        None => match SHARED.get() {
            Some(v) => v.clone(),
            None => {
                let v = std::sync::Arc::new(
                    rustls_platform_verifier::Verifier::new_with_extra_roots(vec![], provider())?,
                );
                SHARED.get_or_init(|| v).clone()
            }
        },
    };
    let recorder = std::sync::Arc::new(ChainRecorder {
        inner,
        // rustls names an IPv6 host without the URL's brackets
        host: host.trim_matches(['[', ']']).to_string(),
        ignore_tls,
        seen: Mutex::new(None),
    });
    let builder = rustls::ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(recorder.clone());
    let mut config = with_client_auth(builder, cfg)?;
    // a resumed session skips certificate verification, so the recorder would see nothing
    config.resumption = rustls::client::Resumption::disabled();
    Ok((config, recorder))
}

/// Accepts any server certificate (the monitor's "ignore TLS errors" option); signatures are
/// still checked so the handshake itself stays sound.
#[derive(Debug)]
struct NoVerify(std::sync::Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for NoVerify {
    fn verify_server_cert(
        &self,
        _: &rustls::pki_types::CertificateDer<'_>,
        _: &[rustls::pki_types::CertificateDer<'_>],
        _: &rustls::pki_types::ServerName<'_>,
        _: &[u8],
        _: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &rustls::pki_types::CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// One certificate of a chain. `position` is its index in the presented chain (0 = leaf).
fn cert_info(der: &[u8], position: usize, now: DateTime<Utc>) -> Option<CertInfo> {
    use sha2::Digest;
    use x509_parser::extensions::GeneralName;
    let (_, cert) = x509_parser::parse_x509_certificate(der).ok()?;
    let time = |t: x509_parser::time::ASN1Time| DateTime::<Utc>::from_timestamp(t.timestamp(), 0);
    let valid_to = time(cert.validity().not_after)?;
    let (subject, issuer) = (cert.subject().to_string(), cert.issuer().to_string());
    // upstream `parseCertificateInfo`: the end of a chain is "self-signed" (leaf) or "root CA"
    let cert_type = match (position == 0, subject == issuer) {
        (true, true) => "self-signed",
        (true, false) => "server",
        (false, true) => "root CA",
        (false, false) => "intermediate CA",
    };
    let subject_alt_names = cert
        .subject_alternative_name()
        .ok()
        .flatten()
        .map(|san| {
            san.value
                .general_names
                .iter()
                .filter_map(|n| match n {
                    GeneralName::DNSName(d) => Some((*d).to_string()),
                    GeneralName::IPAddress(ip) => match <[u8; 4]>::try_from(*ip) {
                        Ok(v4) => Some(std::net::Ipv4Addr::from(v4).to_string()),
                        Err(_) => <[u8; 16]>::try_from(*ip)
                            .ok()
                            .map(|v6| std::net::Ipv6Addr::from(v6).to_string()),
                    },
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();
    Some(CertInfo {
        subject: Some(subject),
        issuer: Some(issuer),
        valid_from: time(cert.validity().not_before),
        valid_to: Some(valid_to),
        // dayjs diff(..., "day") truncates toward zero
        days_remaining: Some((valid_to - now).num_seconds() / 86_400),
        fingerprint256: Some(
            sha2::Sha256::digest(der)
                .iter()
                .map(|b| format!("{b:02X}"))
                .collect::<Vec<_>>()
                .join(":"),
        ),
        cert_type: cert_type.into(),
        subject_alt_names,
    })
}

/// TLS info from the DER certificates a server presented (leaf first); `valid` is decided by the
/// caller. `None` when the leaf cannot be parsed.
pub fn tls_info_from_chain(
    chain: &[impl AsRef<[u8]>],
    valid: bool,
    now: DateTime<Utc>,
) -> Option<TlsInfo> {
    let chain: Vec<CertInfo> = chain
        .iter()
        .enumerate()
        .map_while(|(i, der)| cert_info(der.as_ref(), i, now))
        .collect();
    let leaf = chain.first()?.clone();
    Some(TlsInfo {
        valid,
        valid_to: leaf.valid_to,
        days_remaining: leaf.days_remaining,
        subject: leaf.subject,
        issuer: leaf.issuer,
        fingerprint256: leaf.fingerprint256,
        chain,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_code_ranges() {
        let codes = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert!(check_status_code(200, &codes(&["200-299"])));
        assert!(check_status_code(299, &codes(&["200-299"])));
        assert!(!check_status_code(300, &codes(&["200-299"])));
        assert!(check_status_code(404, &codes(&["200-299", "404"])));
        assert!(!check_status_code(200, &[]));
        assert!(!check_status_code(1000, &codes(&[""])));
        assert!(!check_status_code(200, &codes(&["1-2-3"])));
    }

    #[tokio::test]
    async fn oauth_lifetime_out_of_range_does_not_panic() {
        use crate::http::tests::{ctx, response, serve};
        let url = serve(|_| {
            response(
                "200 OK",
                r#"{"access_token":"t","expires_in":9223372036854775807}"#,
            )
        })
        .await;
        let c = ctx("http", "", serde_json::json!({"oauth_token_url": url}));
        let header = oauth_token(&c.http, &c.monitor, false).await.unwrap();
        assert_eq!(header, "Bearer t");
    }

    #[test]
    fn truncation_is_char_safe() {
        let s = "é".repeat(60);
        assert_eq!(truncate(&s, 50, 47, "...").chars().count(), 50);
        assert_eq!(truncate("short", 50, 47, "..."), "short");
    }

    #[test]
    fn keyword_helpers() {
        assert_eq!(
            keyword_haystack(r#"{ "a": 1, "b": [true] }"#),
            r#"{"a":1,"b":[true]}"#
        );
        assert_eq!(keyword_haystack("<p>hi</p>"), "<p>hi</p>");
        assert_eq!(
            keyword_excerpt("<html>\n<b>Hello</b>   world</html>"),
            "Hello  world"
        );
        assert_eq!(js_number(21.0), "21");
        assert_eq!(js_number(1.5), "1.5");
    }

    #[test]
    fn basic_auth_header() {
        assert_eq!(basic_auth(Some("user"), Some("pass")), "Basic dXNlcjpwYXNz");
    }

    #[test]
    fn proxy_protocols_build() {
        for protocol in ["http", "https", "socks", "socks5", "socks5h", "socks4"] {
            let p = Proxy {
                protocol: protocol.into(),
                host: "127.0.0.1".into(),
                port: 1080,
                ..Default::default()
            };
            assert!(reqwest_proxy(&p).is_ok(), "{protocol}");
        }
    }

    #[test]
    fn large_numbers() {
        assert_eq!(
            js_number(18_446_744_073_709_551_615.0),
            "18446744073709551616"
        );
    }
}
