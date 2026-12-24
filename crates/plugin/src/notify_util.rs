//! Shared helpers for notification providers. OWNER: notify-a agent.
//! Port of upstream server/notification-providers/notification-provider.js helpers.

mod template;

use std::fmt::Write as _;

use reqwest::{RequestBuilder, Response};
use ruptime_core::{Heartbeat, JsonMap, Monitor, Status};
use serde_json::{Value, json};

use crate::NotifyContext;

/// Success message every upstream provider returns.
pub const SENT: &str = "Sent Successfully.";

/// The server's icon for providers that show an avatar: `<Primary Base URL>/icon.png`, when that setting is set.
pub fn icon_url(ctx: &NotifyContext) -> Option<String> {
    ctx.base_url
        .as_deref()
        .filter(|b| !b.is_empty())
        .map(|b| format!("{}/icon.png", b.trim_end_matches('/')))
}

/// Upstream `extractAddress`: the human-readable target of a monitor.
pub fn extract_address(monitor: Option<&Monitor>) -> String {
    monitor
        .map(|m| extract_address_json(&monitor_json(m)))
        .unwrap_or_default()
}

/// A monitor URL fit for a public page: as written, but without the login (`user:password@`). Empty
/// when it is no valid URL and may hold a login.
pub fn strip_login(u: &str) -> String {
    match reqwest::Url::parse(u) {
        Ok(mut url) if !url.username().is_empty() || url.password().is_some() => {
            let _ = url.set_username("");
            let _ = url.set_password(None);
            url.to_string()
        }
        Ok(url) if url.has_host() => u.to_string(),
        _ if u.contains('@') => String::new(),
        _ => u.to_string(),
    }
}

/// A monitor URL fit for notifications and metrics: without userinfo, query or fragment, which may
/// carry credentials. A value that is no valid URL is returned as it is, or empty if it may hold a login.
pub fn redact_url(u: &str) -> String {
    match reqwest::Url::parse(u) {
        // Nothing to strip: keep the text as written (parsing would add a trailing "/").
        Ok(url)
            if url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none() =>
        {
            u.to_string()
        }
        Ok(mut url) if url.has_host() => {
            let _ = url.set_username("");
            let _ = url.set_password(None);
            url.set_query(None);
            url.set_fragment(None);
            url.to_string()
        }
        _ if u.contains('@') => String::new(),
        _ => u.to_string(),
    }
}

/// `extractAddress` over an upstream-shaped `monitorJSON` (`null` gives "").
fn extract_address_json(m: &Value) -> String {
    let s = |k: &str| match m.get(k) {
        Some(Value::String(v)) => v.clone(),
        None | Some(Value::Null) => String::new(),
        Some(v) => v.to_string(),
    };
    match m.get("type").and_then(Value::as_str) {
        None if m.is_null() => String::new(),
        Some("push") => "Heartbeat".into(),
        Some("ping" | "dns") => s("hostname"),
        Some("port" | "gamedig" | "steam") => match m.get("port") {
            Some(p) if !p.is_null() && p != &Value::from(0) && p != &Value::from("") => {
                format!("{}:{}", s("hostname"), s("port"))
            }
            _ => s("hostname"),
        },
        Some("globalping") => match m.get("subtype").and_then(Value::as_str) {
            Some("ping" | "dns") => s("hostname"),
            Some("http") => s("url"),
            _ => String::new(),
        },
        _ => {
            let u = s("url");
            if ["https://", "http://", ""].contains(&u.as_str()) {
                String::new()
            } else {
                u
            }
        }
    }
}

/// Keys upstream's `monitor.toJSON(preloadData, false)` leaves out (server/model/monitor.js). Every
/// secret field of the ruptime monitor types is among them.
pub const SENSITIVE_MONITOR_KEYS: &[&str] = &[
    "headers",
    "body",
    "grpcBody",
    "grpcMetadata",
    "basic_auth_user",
    "basic_auth_pass",
    "oauth_client_id",
    "oauth_client_secret",
    "oauth_token_url",
    "oauth_scopes",
    "oauth_audience",
    "oauth_auth_method",
    "bearer_token",
    "gamedigToken",
    "pushToken",
    "databaseConnectionString",
    "radiusUsername",
    "radiusPassword",
    "radiusSecret",
    "mqttUsername",
    "mqttPassword",
    "mqttWebsocketPath",
    "authWorkstation",
    "authDomain",
    "tlsCa",
    "tlsCert",
    "tlsKey",
    "kafkaProducerSaslOptions",
    "kafkaProducerSaslUsername",
    "kafkaProducerSaslPassword",
    "kafkaProducerSaslAccessKeyId",
    "kafkaProducerSaslSecretAccessKey",
    "kafkaProducerSaslSessionToken",
    "rabbitmqUsername",
    "rabbitmqPassword",
    "sshUsername",
    "sshPassword",
    "sshPrivateKey",
    "sshPassphrase",
];

/// Group part of a monitor's path ("Group / Sub"), `None` for a top-level monitor. Only the
/// trailing " / <name>" is cut off, so a " / " inside the monitor name stays intact.
pub fn group_path(m: &Monitor) -> Option<&str> {
    m.path_name
        .as_deref()?
        .strip_suffix(m.name.as_str())?
        .strip_suffix(" / ")
        .filter(|g| !g.is_empty())
}

/// Upstream `monitorJSON` shape (`monitor.toJSON(preloadData, false)`): type-specific config keys at
/// top level plus the common columns under upstream's names (`maxretries`, `retryInterval`,
/// `ignoreTls`, ...), without the sensitive keys.
pub fn monitor_json(m: &Monitor) -> Value {
    let mut o = m.config.clone();
    // Ancestors from the server's list; a monitor built without it falls back to splitting the path.
    let mut path: Vec<&str> = if m.group_names.is_empty() {
        group_path(m)
            .map(|g| g.split(" / ").collect())
            .unwrap_or_default()
    } else {
        m.group_names.iter().map(String::as_str).collect()
    };
    path.push(&m.name);
    let tags: Vec<Value> = m
        .tags
        .iter()
        .map(|t| json!({"tag_id": t.tag_id, "monitor_id": t.monitor_id, "name": t.name, "color": t.color, "value": t.value}))
        .collect();
    let common = json!({
        "id": m.id,
        "name": m.name,
        "description": m.description,
        "parent": m.parent_id,
        "type": m.kind,
        "url": m.url.as_deref().map(redact_url).unwrap_or_default(),
        "hostname": m.hostname,
        "port": m.port,
        "maxretries": m.max_retries,
        "weight": m.weight,
        "active": m.active,
        "timeout": m.timeout,
        "interval": m.interval,
        "retryInterval": m.retry_interval,
        "resendInterval": m.resend_interval,
        "expiryNotification": m.expiry_notification,
        "ignoreTls": m.ignore_tls,
        "upsideDown": m.upside_down,
        "accepted_statuscodes": m.accepted_statuscodes,
        "proxyId": m.proxy_id,
        "notificationIDList": m.notification_ids,
        "tags": tags,
        "path": path,
        "pathName": m.path_name.clone().unwrap_or_else(|| m.name.clone()),
        "includeSensitiveData": false,
    });
    if let Value::Object(c) = common {
        o.extend(c);
    }
    for k in SENSITIVE_MONITOR_KEYS {
        o.remove(*k);
    }
    // node URLs may carry a login; upstream sends them, so they only go when one does
    if o.get("rabbitmqNodes")
        .is_some_and(|n| n.to_string().contains('@'))
    {
        o.remove("rabbitmqNodes");
    }
    Value::Object(o)
}

/// Upstream `heartbeatJSON` shape as built by `Monitor.sendNotification`: times in `ctx.timezone`
/// (unknown names fall back to UTC) and `lastDownTime` for UP beats when known.
pub fn heartbeat_json(h: &Heartbeat, ctx: &NotifyContext) -> Value {
    let msg = if h.msg.is_empty() {
        "N/A"
    } else {
        h.msg.as_str()
    };
    let tz: chrono_tz::Tz = ctx.timezone.parse().unwrap_or(chrono_tz::UTC);
    let local = h.time.with_timezone(&tz);
    let mut v = json!({
        "monitorID": h.monitor_id,
        "status": i16::from(h.status),
        "time": h.time.format("%Y-%m-%d %H:%M:%S%.3f").to_string(),
        "msg": msg,
        "ping": h.ping,
        "important": h.important,
        "duration": h.duration,
        "retries": h.retries,
        "response": h.response,
        "down_count": h.down_count,
        "timezone": tz.name(),
        "timezoneOffset": local.format("%:z").to_string(),
        "localDateTime": local.format("%Y-%m-%d %H:%M:%S").to_string(),
    });
    if let Some(t) = ctx.last_down_time.filter(|_| h.status == Status::Up) {
        v["lastDownTime"] = t.format("%Y-%m-%d %H:%M:%S%.3f").to_string().into();
    }
    v
}

/// `monitorJSON` of the context, `null` for test sends.
pub fn ctx_monitor_json(ctx: &NotifyContext) -> Value {
    ctx.monitor
        .as_ref()
        .map(monitor_json)
        .unwrap_or(Value::Null)
}

/// `heartbeatJSON` of the context, `null` for test sends.
pub fn ctx_heartbeat_json(ctx: &NotifyContext) -> Value {
    ctx.heartbeat
        .as_ref()
        .map(|h| heartbeat_json(h, ctx))
        .unwrap_or(Value::Null)
}

/// Heartbeat status, `None` for test sends.
pub fn status(ctx: &NotifyContext) -> Option<Status> {
    ctx.heartbeat.as_ref().map(|h| h.status)
}

/// True when the heartbeat is DOWN.
pub fn is_down(ctx: &NotifyContext) -> bool {
    status(ctx) == Some(Status::Down)
}

/// True when the heartbeat is UP.
pub fn is_up(ctx: &NotifyContext) -> bool {
    status(ctx) == Some(Status::Up)
}

/// Template `status` variable: "⚠️ Test", "🔴 Down" or "✅ Up".
pub fn status_text(ctx: &NotifyContext) -> &'static str {
    match status(ctx) {
        None => "⚠️ Test",
        Some(Status::Down) => "🔴 Down",
        Some(_) => "✅ Up",
    }
}

/// Upstream `renderTemplate` (LiquidJS defaults: unknown variables, keys and filters are skipped).
pub fn render_template(template: &str, ctx: &NotifyContext) -> anyhow::Result<String> {
    render_template_json(
        template,
        &ctx.msg,
        ctx_monitor_json(ctx),
        ctx_heartbeat_json(ctx),
    )
}

/// `renderTemplate` with caller-built `monitorJSON` / `heartbeatJSON` (`null` for test sends),
/// e.g. values escaped for the target markup.
pub fn render_template_json(
    template: &str,
    msg: &str,
    monitor_json: Value,
    heartbeat_json: Value,
) -> anyhow::Result<String> {
    let (name, address) = if monitor_json.is_null() {
        (
            "Monitor Name not available".to_string(),
            "testing.hostname".to_string(),
        )
    } else {
        let name = match monitor_json.get("name") {
            Some(Value::String(n)) => n.clone(),
            _ => String::new(),
        };
        (name, extract_address_json(&monitor_json))
    };
    let st = match heartbeat_json.get("status") {
        None => "⚠️ Test",
        Some(s) if s == &Value::from(0) => "🔴 Down",
        Some(_) => "✅ Up",
    };
    template::render(
        template,
        json!({
        "STATUS": st,
        "NAME": name,
        "HOSTNAME_OR_URL": address,
        "status": st,
        "name": name,
        "hostnameOrURL": address,
        "monitorJSON": monitor_json,
        "heartbeatJSON": heartbeat_json,
        "msg": msg,
        }),
    )
}

// ---------- HTTP helpers (axios equivalents) ----------

/// Upstream `throwGeneralAxiosError` for transport errors: message plus underlying causes.
pub fn axios_error(e: &reqwest::Error) -> anyhow::Error {
    let mut msg = e.to_string();
    // the URL may carry secrets (tokens in path/query); axios messages don't include it either
    if let Some(u) = e.url() {
        msg = msg.replace(&format!(" for url ({u})"), "");
    }
    let mut causes = Vec::new();
    let mut src = std::error::Error::source(e);
    while let Some(s) = src {
        causes.push(s.to_string());
        src = s.source();
    }
    if !causes.is_empty() {
        msg.push_str(" - cause: ");
        msg.push_str(&causes.join("; "));
    }
    anyhow::anyhow!(msg)
}

/// Upstream `throwGeneralAxiosError` for a non-2xx response, in axios' wording, e.g.
/// `Request failed with status code 400 (code=ERR_BAD_REQUEST) (HTTP 400 Bad Request) {"error":"x"}`.
pub fn http_status_error(status: reqwest::StatusCode, body: &str) -> anyhow::Error {
    let code = if status.is_server_error() {
        "ERR_BAD_RESPONSE"
    } else {
        "ERR_BAD_REQUEST"
    };
    let mut msg = format!(
        "Request failed with status code {} (code={code}) (HTTP {}",
        status.as_u16(),
        status.as_u16()
    );
    if let Some(reason) = status.canonical_reason() {
        let _ = write!(msg, " {reason}");
    }
    msg.push(')');
    if !body.is_empty() {
        // axios parses JSON bodies; objects are re-serialized compactly, strings shown as-is
        let shown = match serde_json::from_str::<Value>(body) {
            Ok(Value::String(s)) => s,
            Ok(v) => v.to_string(),
            Err(_) => body.to_string(),
        };
        let _ = write!(msg, " {shown}");
    }
    anyhow::anyhow!(msg)
}

/// Send a request like axios does: transport errors and non-2xx statuses become upstream-style errors.
pub async fn send(req: RequestBuilder) -> anyhow::Result<Response> {
    let resp = req.send().await.map_err(|e| axios_error(&e))?;
    if resp.status().is_success() {
        return Ok(resp);
    }
    let status = resp.status();
    let body = resp.text().await.unwrap_or_default();
    Err(http_status_error(status, &body))
}

/// Client for providers with an "ignore TLS errors" switch: no certificate check, and still through
/// env `notification_proxy` / `NOTIFICATION_PROXY` like the engine's notification client.
pub fn insecure_client() -> anyhow::Result<reqwest::Client> {
    insecure_client_with(notification_proxy())
}

/// Env `notification_proxy` / `NOTIFICATION_PROXY` (upstream `getAxiosConfigWithProxy`), with
/// `socks://` as SOCKS5 with remote DNS like upstream's socks-proxy-agent.
pub fn notification_proxy() -> Option<String> {
    let p = std::env::var("notification_proxy")
        .or_else(|_| std::env::var("NOTIFICATION_PROXY"))
        .ok()?;
    Some(
        p.strip_prefix("socks://")
            .map(|rest| format!("socks5h://{rest}"))
            .unwrap_or(p),
    )
}

fn insecure_client_with(proxy: Option<String>) -> anyhow::Result<reqwest::Client> {
    let mut b = reqwest::Client::builder().danger_accept_invalid_certs(true);
    if let Some(p) = proxy {
        // an invalid proxy URL is ignored, as the engine does (it logs it once)
        if let Ok(p) = reqwest::Proxy::all(&p) {
            b = b.proxy(p);
        }
    }
    Ok(b.build()?)
}

/// `axios.post(url, body)` with a JSON body.
pub async fn post_json(
    http: &reqwest::Client,
    url: &str,
    body: &Value,
) -> anyhow::Result<Response> {
    send(http.post(url).json(body)).await
}

/// Response body as JSON (axios `response.data`); non-JSON bodies become a JSON string.
pub async fn json_body(resp: Response) -> anyhow::Result<Value> {
    let text = resp.text().await.map_err(|e| axios_error(&e))?;
    Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
}

/// JavaScript `encodeURIComponent`.
pub fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

// ---------- Config access (values are whatever the form stored) ----------

/// Config value as a string: strings as-is, numbers/bools stringified, missing/null as "".
pub fn cfg_str(config: &JsonMap, key: &str) -> String {
    match config.get(key) {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    }
}

/// Config value as a non-empty string.
pub fn cfg_opt(config: &JsonMap, key: &str) -> Option<String> {
    Some(cfg_str(config, key)).filter(|s| !s.is_empty())
}

/// Template of a provider whose "use template" switch is on. A missing or empty one is an error, as
/// upstream's `renderTemplate` fails on it, instead of an empty message being posted.
pub fn cfg_template(config: &JsonMap, key: &str) -> anyhow::Result<String> {
    cfg_opt(config, key).ok_or_else(|| anyhow::anyhow!("The message template is empty"))
}

/// Notification rule: JavaScript truthiness, as upstream providers test `if (notification.x)` ("false" is true).
pub fn cfg_bool(config: &JsonMap, key: &str) -> bool {
    match config.get(key) {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

/// Monitor rule: stored flags (true, non-zero numbers, "true"/"1" as imported from upstream 0/1 columns);
/// anything else, including "false"/"0"/""/null, is false.
pub fn cfg_flag(config: &JsonMap, key: &str) -> bool {
    match config.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => matches!(s.trim(), "true" | "1"),
        _ => false,
    }
}

/// User-Agent ruptime sends on outgoing HTTP requests.
pub const USER_AGENT: &str = concat!("ruptime/", env!("CARGO_PKG_VERSION"));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redact_url_drops_credentials_and_query() {
        assert_eq!(
            redact_url("https://user:pw@h.example:8443/health?token=abc#x"),
            "https://h.example:8443/health"
        );
        assert_eq!(redact_url("https://"), "https://");
        assert_eq!(redact_url("https://example.com"), "https://example.com");
        assert_eq!(redact_url(""), "");
        for invalid in ["https://user:pw@h.example:99999/x", "user:pw@h.example"] {
            assert_eq!(redact_url(invalid), "");
        }
    }

    #[test]
    fn strip_login_keeps_the_rest() {
        assert_eq!(
            strip_login("https://user:pw@h.example:8443/a?b=c#d"),
            "https://h.example:8443/a?b=c#d"
        );
        assert_eq!(strip_login("https://user@h.example/"), "https://h.example/");
        for same in ["https://h.example", "https://", ""] {
            assert_eq!(strip_login(same), same);
        }
        for invalid in ["https://user:pw@h.example:99999/x", "user:pw@h.example"] {
            assert_eq!(strip_login(invalid), "");
        }
    }

    #[test]
    fn cfg_flag_vs_cfg_bool() {
        let c: JsonMap = serde_json::from_value(serde_json::json!({
            "t": true, "one": 1, "s1": "1", "st": "true", "sf": "false", "s0": "0", "e": "", "n": null, "z": 0
        }))
        .unwrap();
        for k in ["t", "one", "s1", "st"] {
            assert!(cfg_flag(&c, k), "{k}");
        }
        for k in ["sf", "s0", "e", "n", "z", "missing"] {
            assert!(!cfg_flag(&c, k), "{k}");
        }
        assert!(cfg_bool(&c, "sf"), "JS truthiness: \"false\" is truthy");
    }

    fn ctx(monitor: Option<Monitor>, heartbeat: Option<Heartbeat>) -> NotifyContext {
        NotifyContext {
            msg: "hello".into(),
            monitor,
            heartbeat,
            http: reqwest::Client::new(),
            base_url: None,
            timezone: "UTC".into(),
            last_down_time: None,
            details: Default::default(),
        }
    }

    #[test]
    fn template_test_send_is_lenient() {
        let c = ctx(None, None);
        let out = render_template(
            "{{status}} {{name}} {{hostnameOrURL}} {{msg}} [{{monitorJSON.name}}] [{{nope.x.y}}]",
            &c,
        );
        assert_eq!(
            out.ok().as_deref(),
            Some("⚠️ Test Monitor Name not available testing.hostname hello [] []")
        );
        let out = render_template("{% if monitorJSON %}m{% else %}none{% endif %}", &c);
        assert_eq!(out.ok().as_deref(), Some("none"));
    }

    #[test]
    fn template_with_monitor() {
        let m = Monitor {
            name: "Site".into(),
            url: Some("https://x.test".into()),
            ..Default::default()
        };
        let h = Heartbeat {
            status: Status::Down,
            msg: "boom".into(),
            ..Default::default()
        };
        let c = ctx(Some(m), Some(h));
        let out = render_template(
            "{{STATUS}}|{{NAME}}|{{HOSTNAME_OR_URL}}|{{monitorJSON.type}}|{{heartbeatJSON.msg}}|{{heartbeatJSON.status}}",
            &c,
        );
        assert_eq!(
            out.ok().as_deref(),
            Some("🔴 Down|Site|https://x.test|http|boom|0")
        );
    }

    #[test]
    fn status_error_format() {
        let e = http_status_error(reqwest::StatusCode::BAD_REQUEST, r#"{"error": "bad"}"#);
        assert_eq!(
            e.to_string(),
            r#"Request failed with status code 400 (code=ERR_BAD_REQUEST) (HTTP 400 Bad Request) {"error":"bad"}"#
        );
        let e = http_status_error(reqwest::StatusCode::BAD_GATEWAY, "");
        assert_eq!(
            e.to_string(),
            "Request failed with status code 502 (code=ERR_BAD_RESPONSE) (HTTP 502 Bad Gateway)"
        );
    }

    #[tokio::test]
    async fn transport_error_hides_url_and_shows_cause() {
        let e = send(reqwest::Client::new().get("http://127.0.0.1:1/message?token=SECRET"))
            .await
            .err()
            .map(|e| e.to_string());
        let e = e.unwrap_or_default();
        assert!(!e.contains("SECRET"), "{e}");
        assert!(e.contains(" - cause: "), "{e}");
    }

    #[test]
    fn template_upstream_placeholders() {
        let m = Monitor {
            name: "Site".into(),
            kind: "port".into(),
            hostname: Some("h".into()),
            port: Some(80),
            ..Default::default()
        };
        let c = ctx(
            Some(m),
            Some(Heartbeat {
                status: Status::Up,
                ..Default::default()
            }),
        );
        let out = render_template(
            "{{ monitorJSON['name'] }} {{ heartbeatJSON['msg'] }} {% if heartbeatJSON['status'] == 1 %}up{% endif %} {{ hostnameOrURL }}",
            &c,
        );
        assert_eq!(out.ok().as_deref(), Some("Site N/A up h:80"));
    }

    #[test]
    fn heartbeat_json_uses_timezone_and_last_down() {
        let time = chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap_or_default();
        let h = Heartbeat {
            status: Status::Up,
            time,
            ..Default::default()
        };
        let mut c = ctx(None, Some(h.clone()));
        c.timezone = "Europe/Vienna".into();
        c.last_down_time = Some(time);
        let v = heartbeat_json(&h, &c);
        assert_eq!(v["timezone"], "Europe/Vienna");
        assert_eq!(v["timezoneOffset"], "+01:00");
        assert_eq!(v["localDateTime"], "2023-11-14 23:13:20");
        assert_eq!(v["time"], "2023-11-14 22:13:20.000");
        assert_eq!(v["lastDownTime"], "2023-11-14 22:13:20.000");
        c.timezone = "Not/AZone".into();
        assert_eq!(heartbeat_json(&h, &c)["timezone"], "UTC");
    }

    #[test]
    fn template_json_and_path_name() {
        let out = render_template_json(
            "{{name}}|{{hostnameOrURL}}|{{status}}",
            "m",
            json!({"name": "N", "type": "ping", "hostname": "h"}),
            json!({"status": 0}),
        );
        assert_eq!(out.ok().as_deref(), Some("N|h|🔴 Down"));
        let m = Monitor {
            name: "C".into(),
            path_name: Some("P / C".into()),
            ..Default::default()
        };
        assert_eq!(monitor_json(&m)["pathName"], "P / C");
        assert_eq!(monitor_json(&m)["path"], json!(["P", "C"]));
    }

    #[test]
    fn path_never_splits_the_monitor_name() {
        let m = |name: &str, path: Option<&str>| Monitor {
            name: name.into(),
            path_name: path.map(Into::into),
            ..Default::default()
        };
        let top = m("a / b", Some("a / b"));
        assert_eq!(group_path(&top), None);
        assert_eq!(monitor_json(&top)["path"], json!(["a / b"]));
        let nested = m("a / b", Some("G / S / a / b"));
        assert_eq!(group_path(&nested), Some("G / S"));
        assert_eq!(monitor_json(&nested)["path"], json!(["G", "S", "a / b"]));
        assert_eq!(group_path(&m("x", None)), None);
        assert_eq!(monitor_json(&m("x", None))["path"], json!(["x"]));
        // a path that does not end in the name is not guessed at
        assert_eq!(group_path(&m("x", Some("G / y"))), None);
        // a group whose own name contains the separator stays one element
        let slash_group = Monitor {
            name: "x".into(),
            path_name: Some("A / B / x".into()),
            group_names: vec!["A / B".into()],
            ..Default::default()
        };
        assert_eq!(monitor_json(&slash_group)["path"], json!(["A / B", "x"]));
    }

    #[test]
    fn monitor_json_omits_sensitive_data() {
        let mut m = Monitor {
            name: "Site".into(),
            push_token: Some("SECRET-push".into()),
            ..Default::default()
        };
        for k in SENSITIVE_MONITOR_KEYS {
            m.config.insert((*k).into(), json!(format!("SECRET-{k}")));
        }
        m.config.insert("keyword".into(), json!("visible"));
        m.config
            .insert("rabbitmqNodes".into(), json!(["https://u:SECRET@mq"]));
        let v = monitor_json(&m);
        assert!(!v.to_string().contains("SECRET"), "{v}");
        assert_eq!(v["includeSensitiveData"], false);
        assert_eq!(v["keyword"], "visible");
        let c = ctx(Some(m), None);
        let tpl: String = SENSITIVE_MONITOR_KEYS
            .iter()
            .map(|k| format!("[{{{{ monitorJSON.{k} }}}}]"))
            .collect();
        let out = render_template(&format!("{tpl}{{{{ monitorJSON }}}}"), &c);
        let out = out.unwrap_or_else(|e| e.to_string());
        assert!(
            out.starts_with(&"[]".repeat(SENSITIVE_MONITOR_KEYS.len())),
            "{out}"
        );
        assert!(!out.contains("SECRET"), "{out}");
    }

    #[test]
    fn heartbeat_json_has_response() {
        let h = Heartbeat {
            response: Some("body".into()),
            ..Default::default()
        };
        assert_eq!(heartbeat_json(&h, &ctx(None, None))["response"], "body");
        let none = heartbeat_json(&Heartbeat::default(), &ctx(None, None));
        assert_eq!(none["response"], Value::Null);
    }

    #[test]
    fn template_arrays_are_lenient() {
        let out = render_template_json(
            "[{{ monitorJSON.tags[0].name }}][{{ monitorJSON.tags[0].missing }}][{{ monitorJSON.tags[5].name }}]\
             [{{ monitorJSON.tags.first.name }}][{{ monitorJSON.tags.size }}]\
             {% for t in monitorJSON.tags %}{{ t.name }},{% endfor %}",
            "m",
            json!({"name": "N", "tags": [{"name": "a"}, {"name": "b"}]}),
            Value::Null,
        );
        assert_eq!(
            out.map_err(|e| e.to_string()),
            Ok("[a][][][a][2]a,b,".to_string())
        );
    }

    fn render(tpl: &str, monitor: Value) -> Result<String, String> {
        render_template_json(tpl, "m", monitor, Value::Null).map_err(|e| e.to_string())
    }

    /// Expected outputs recorded from LiquidJS 10.30 (upstream's `liquidjs ~10.30.1`) with the
    /// options and context shape of upstream's `renderTemplate` and this monitorJSON.
    #[test]
    fn template_matches_liquidjs() {
        let m = json!({"name": "N", "z": 1, "a": 2, "nul": null, "f": 1.5, "s": "é",
            "tags": [{"name": "a", "value": ""}, {"name": "b"}], "codes": ["200-299"],
            "o": {"k": 1, "j": {"x": 2}}, "mix": [1, "a", null, true, 2.5],
            "nested": [[1, 2], [3]], "b": false, "empty": []});
        let cases = [
            (
                "[{{ monitorJSON.tags.foo }}][{{ monitorJSON.tags.foo.bar }}][{{ monitorJSON.tags.size }}][{{ monitorJSON.tags.first.name }}][{{ monitorJSON.tags.last.name }}][{{ monitorJSON.tags[-1].name }}][{{ monitorJSON.tags[9].name }}]",
                "[][][2][a][b][b][]",
            ),
            (
                "{% for p in monitorJSON.o %}[{{ p[0] }}|{{ p[1].x }}|{{ p[1] | json }}|{{ p.size }}|{{ p.first }}|{{ p[5] }}]{% endfor %}",
                "[k||1|2|k|][j|2|{\"x\":2}|2|j|]",
            ),
            (
                "{{ monitorJSON | json }}",
                "{\"name\":\"N\",\"z\":1,\"a\":2,\"nul\":null,\"f\":1.5,\"s\":\"é\",\"tags\":[{\"name\":\"a\",\"value\":\"\"},{\"name\":\"b\"}],\"codes\":[\"200-299\"],\"o\":{\"k\":1,\"j\":{\"x\":2}},\"mix\":[1,\"a\",null,true,2.5],\"nested\":[[1,2],[3]],\"b\":false,\"empty\":[]}",
            ),
            (
                "{{ monitorJSON.o | json: 2 }}",
                "{\n  \"k\": 1,\n  \"j\": {\n    \"x\": 2\n  }\n}",
            ),
            (
                "[{{ monitorJSON.missing | json }}][{{ nope | json }}][{{ monitorJSON.nul | json }}][{{ heartbeatJSON | json }}][{{ monitorJSON.tags[1].value | json }}][{{ nope.a.b | json }}]",
                "[][][null][null][][]",
            ),
            (
                "{% for t in monitorJSON.tags %}[{{ t | json }}][{{ t.value | json }}][{{ t.missing }}]{% endfor %}",
                "[{\"name\":\"a\",\"value\":\"\"}][\"\"][][{\"name\":\"b\"}][][]",
            ),
            (
                "[{{ name.x }}][{{ name.size }}][{{ monitorJSON.f | json }}][{{ monitorJSON.codes | json: \"--\" }}][{{ monitorJSON.codes | json: 0 }}][{{ monitorJSON.codes | json: 20 }}]",
                "[][1][1.5][[\n--\"200-299\"\n]][[\"200-299\"]][[\n          \"200-299\"\n]]",
            ),
            (
                "{% for c in monitorJSON.codes %}[{{ c }}{{ c.x }}]{% endfor %}{% for c in name %}[{{ c }}]{% endfor %}{% for c in monitorJSON.f %}x{% else %}e{% endfor %}",
                "[200-299][N]e",
            ),
            (
                "{% for i in (1..5) offset:1 limit:2 reversed %}{{ i }}{% endfor %}|{% for i in (1..5) reversed offset:1 limit:2 %}{{ i }}{% endfor %}|{% for i in (1..3) offset:1 limit:5 %}{{ i }}{% endfor %}",
                "32|32|23",
            ),
            ("{{ name | nosuchfilter: 1 | upcase }}", "N"),
            (
                "{% assign m = monitorJSON.o.j %}{{ m | json }}[{{ m.zz }}]",
                "{\"x\":2}[]",
            ),
            (
                "{% for t in monitorJSON.tags %}{% if name == monitorJSON.name %}eq{% endif %}{% if name == msg %}bad{% endif %}{{ nope.z }}{% endfor %}",
                "eqeq",
            ),
            ("{% increment x %}{{ x }}", "01"),
            (
                "{% for t in monitorJSON.tags %}{% for c in monitorJSON.codes %}{{ forloop.parentloop.index }}{{ forloop.index }}{{ t.x }}{{ c.y }}{% endfor %}{% if forloop.last %}L{% endif %}{% endfor %}",
                "11L",
            ),
            (
                "{% for t in monitorJSON.tags %}{% if forloop.first %}{% continue %}{% endif %}{{ t.name }}{% break %}{% endfor %}",
                "b",
            ),
            (
                "{{ status }} {{ name }} [{{ hostnameOrURL }}] {{ msg }} [{{ monitorJSON.name }}] [{{ nope.x.y }}]",
                "⚠️ Test N [] m [N] []",
            ),
            (
                "{% if monitorJSON.missing == nil %}nil{% endif %}{% if monitorJSON.missing %}t{% else %}f{% endif %}{{ monitorJSON.missing | default: \"d\" }}",
                "nilfd",
            ),
            (
                "[{{ monitorJSON.s.size }}][{{ name.size }}][{{ monitorJSON.s | size }}][{{ monitorJSON.f.size }}][{{ monitorJSON.tags.size }}][{{ monitorJSON.o.size }}]",
                "[1][1][1][][2][2]",
            ),
            (
                "[{{ monitorJSON.tags }}][{{ monitorJSON.o }}][{{ monitorJSON.codes }}][{{ monitorJSON.mix }}][{{ monitorJSON.nested }}][{{ monitorJSON.nul }}][{{ monitorJSON.b }}][{{ monitorJSON.f }}]",
                "[[object Object][object Object]][[object Object]][200-299][1atrue2.5][123][][false][1.5]",
            ),
            (
                "{% for p in monitorJSON.o %}[{{ p }}]{% endfor %}",
                "[k1][j[object Object]]",
            ),
            (
                "{% tablerow t in monitorJSON.tags %}{{ t.name }}{{ t.missing }}{{ tablerowloop.index }}{{ tablerowloop.col }}{% endtablerow %}",
                "<tr class=\"row1\"><td class=\"col1\">a11</td><td class=\"col2\">b22</td></tr>",
            ),
            (
                "{% tablerow c in monitorJSON.mix cols:2 %}{{ c }}{% endtablerow %}",
                "<tr class=\"row1\"><td class=\"col1\">1</td><td class=\"col2\">a</td></tr><tr class=\"row2\"><td class=\"col1\"></td><td class=\"col2\">true</td></tr><tr class=\"row3\"><td class=\"col1\">2.5</td></tr>",
            ),
            (
                "{% tablerow p in monitorJSON.o %}{{ p[0] }}{{ p[1].x }}{% endtablerow %}",
                "<tr class=\"row1\"><td class=\"col1\">k</td><td class=\"col2\">j2</td></tr>",
            ),
            (
                "{% tablerow i in (1..5) offset:1 limit:3 cols:2 %}{{ i }}{{ tablerowloop.col_first }}{{ tablerowloop.col_last }}{{ tablerowloop.row }}{% endtablerow %}",
                "<tr class=\"row1\"><td class=\"col1\">2truefalse1</td><td class=\"col2\">3falsetrue1</td></tr><tr class=\"row2\"><td class=\"col1\">4truefalse2</td></tr>",
            ),
            (
                "{% tablerow c in monitorJSON.empty %}x{% endtablerow %}|{% tablerow c in name %}{{ c }}{% endtablerow %}",
                "|<tr class=\"row1\"><td class=\"col1\">N</td></tr>",
            ),
            (
                "{{ monitorJSON.mix | join: \"-\" }}|{{ monitorJSON.s | upcase }}",
                "1-a--true-2.5|É",
            ),
            (
                "[{{ monitorJSON.s | size }}][{{ monitorJSON.o | size }}][{{ monitorJSON.f | size }}][{{ monitorJSON.tags | size }}][{{ nope | size }}][{{ monitorJSON.nul | size }}]{% for p in monitorJSON.o %}[{{ p | size }}{{ p.size }}]{% endfor %}",
                "[1][0][0][2][0][0][22][22]",
            ),
            (
                "{% for c in monitorJSON.codes %}[{{ c.size }}]{% endfor %}[{{ monitorJSON.b.size }}][{{ monitorJSON.mix | append: \"!\" }}]",
                "[7][][1atrue2.5!]",
            ),
            ("{% if monitorJSON.name contains 'N' %}c{% endif %}", "c"),
        ];
        for (tpl, want) in cases {
            assert_eq!(render(tpl, m.clone()), Ok(want.to_string()), "{tpl}");
        }
    }

    #[test]
    fn template_json_filter_matches_json_stringify() {
        let m = json!({"name": "N", "n": 1.0, "f": 1.5, "nul": null, "a": [1, "x"], "o": {"b": true, "e": []}});
        let cases = [
            ("{{ monitorJSON.o | json }}", r#"{"b":true,"e":[]}"#),
            ("{{ monitorJSON.a | json }}", r#"[1,"x"]"#),
            ("{{ name | json }}", r#""N""#),
            (
                "{{ monitorJSON.n | json }}|{{ monitorJSON.f | json }}",
                "1|1.5",
            ),
            (
                "{{ monitorJSON.nul | json }}|{{ monitorJSON.missing | json }}",
                "null|",
            ),
            ("{{ heartbeatJSON | json }}", "null"),
            (
                "{{ monitorJSON.o | json: 2 }}",
                "{\n  \"b\": true,\n  \"e\": []\n}",
            ),
            ("{{ monitorJSON.a | json: '--' }}", "[\n--1,\n--\"x\"\n]"),
            ("{{ monitorJSON.a | json: 0 }}", r#"[1,"x"]"#),
            ("{{ name | jsonify }}", r#""N""#),
            // JSON's 1.0 is JavaScript's 1
            ("{{ monitorJSON.n }}", "1"),
        ];
        for (tpl, want) in cases {
            assert_eq!(render(tpl, m.clone()), Ok(want.to_string()), "{tpl}");
        }
    }

    #[tokio::test]
    async fn insecure_client_uses_the_notification_proxy() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
        let Ok(listener) = listener else {
            panic!("bind failed");
        };
        let addr = listener.local_addr().map(|a| a.to_string());
        let addr = addr.unwrap_or_default();
        let seen = tokio::spawn(async move {
            let Ok((mut s, _)) = listener.accept().await else {
                return String::new();
            };
            let mut buf = vec![0u8; 2048];
            let n = s.read(&mut buf).await.unwrap_or(0);
            let _ = s
                .write_all(b"HTTP/1.1 200 OK\r\ncontent-length: 2\r\nconnection: close\r\n\r\nok")
                .await;
            String::from_utf8_lossy(&buf[..n]).into_owned()
        });
        let client = insecure_client_with(Some(format!("http://{addr}")));
        let Ok(client) = client else {
            panic!("client");
        };
        let body = match client.get("http://target.invalid/x").send().await {
            Ok(r) => r.text().await.unwrap_or_default(),
            Err(e) => e.to_string(),
        };
        assert_eq!(body, "ok");
        let req = seen.await.unwrap_or_default();
        assert!(req.starts_with("GET http://target.invalid/x"), "{req}");
        // an invalid proxy is ignored rather than failing the send
        assert!(insecure_client_with(Some("::not a url::".into())).is_ok());
        assert!(insecure_client_with(None).is_ok());
    }

    #[test]
    fn uri_component() {
        assert_eq!(
            encode_uri_component("a@b.c d/é(x)"),
            "a%40b.c%20d%2F%C3%A9(x)"
        );
    }

    #[test]
    fn config_access() {
        let c: JsonMap = serde_json::from_value(json!({"a": "x", "n": 5, "b": "", "t": true}))
            .unwrap_or_default();
        assert_eq!(cfg_str(&c, "n"), "5");
        assert_eq!(cfg_opt(&c, "b"), None);
        assert_eq!(cfg_template(&c, "a").ok().as_deref(), Some("x"));
        assert_eq!(
            cfg_template(&c, "b")
                .err()
                .map(|e| e.to_string())
                .as_deref(),
            Some("The message template is empty")
        );
        assert!(
            cfg_bool(&c, "t") && cfg_bool(&c, "a") && !cfg_bool(&c, "b") && !cfg_bool(&c, "zz")
        );
    }
}
