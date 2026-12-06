//! Shared helpers for notification providers. OWNER: notify-a agent.
//! Port of upstream server/notification-providers/notification-provider.js helpers.
#![expect(
    deprecated,
    reason = "liquid's ObjectView/ValueView traits are defined over its deprecated kstring aliases"
)]

use std::fmt::Write as _;

use liquid::ObjectView;
use liquid::model::{
    ArrayView, DisplayCow, KString, KStringCow, State, Value as LValue, ValueView,
};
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
    // shortcut: ancestors come from the joined path, so a group named "A / B" becomes two elements.
    let mut path: Vec<&str> = group_path(m)
        .map(|g| g.split(" / ").collect())
        .unwrap_or_default();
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
        "url": m.url.clone().unwrap_or_default(),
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

/// Upstream `renderTemplate` (LiquidJS, non-strict: unknown variables and indexes render empty).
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
    let parser = liquid::ParserBuilder::with_stdlib().build()?;
    let tpl = parser.parse(template)?;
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
    let globals = Lax::from_json(json!({
        "STATUS": st,
        "NAME": name,
        "HOSTNAME_OR_URL": address,
        "status": st,
        "name": name,
        "hostnameOrURL": address,
        "monitorJSON": monitor_json,
        "heartbeatJSON": heartbeat_json,
        "msg": msg,
    }))?;
    Ok(tpl.render(&globals)?)
}

/// Lenient liquid value: objects (and nil) answer every key and arrays every index, missing ones
/// with nil, like LiquidJS.
/// shortcut: a missing key is still an error on a scalar (`name.x`) and on a `for` loop variable
/// (liquid copies loop items into its own strict values); needs a custom `for` tag to lift.
#[derive(Debug)]
enum Lax {
    Nil,
    Val(LValue),
    Arr(Vec<Lax>),
    Obj(Vec<(KString, Lax)>),
}

static NIL: Lax = Lax::Nil;

impl Lax {
    fn from_json(v: Value) -> anyhow::Result<Lax> {
        Ok(match v {
            Value::Null => Lax::Nil,
            Value::Array(a) => Lax::Arr(
                a.into_iter()
                    .map(Lax::from_json)
                    .collect::<anyhow::Result<_>>()?,
            ),
            Value::Object(m) => Lax::Obj(
                m.into_iter()
                    .map(|(k, v)| Ok((KString::from(k), Lax::from_json(v)?)))
                    .collect::<anyhow::Result<_>>()?,
            ),
            other => Lax::Val(liquid::model::to_value(&other)?),
        })
    }
}

impl ValueView for Lax {
    fn as_debug(&self) -> &dyn std::fmt::Debug {
        self
    }
    fn render(&self) -> DisplayCow<'_> {
        match self {
            Lax::Val(v) => v.render(),
            _ => DisplayCow::Owned(Box::new(self.to_value().render().to_string())),
        }
    }
    fn source(&self) -> DisplayCow<'_> {
        match self {
            Lax::Val(v) => v.source(),
            _ => DisplayCow::Owned(Box::new(self.to_value().source().to_string())),
        }
    }
    fn type_name(&self) -> &'static str {
        match self {
            Lax::Nil => "nil",
            Lax::Val(v) => v.type_name(),
            Lax::Arr(_) => "array",
            Lax::Obj(_) => "object",
        }
    }
    fn query_state(&self, state: State) -> bool {
        match self {
            Lax::Nil => LValue::Nil.query_state(state),
            Lax::Val(v) => v.query_state(state),
            Lax::Arr(a) => match state {
                State::Truthy => true,
                State::DefaultValue | State::Empty | State::Blank => a.is_empty(),
            },
            Lax::Obj(o) => match state {
                State::Truthy => true,
                State::DefaultValue | State::Empty | State::Blank => o.is_empty(),
            },
        }
    }
    fn to_kstr(&self) -> KStringCow<'_> {
        match self {
            Lax::Val(v) => v.to_kstr(),
            _ => KStringCow::from_string(self.render().to_string()),
        }
    }
    fn to_value(&self) -> LValue {
        match self {
            Lax::Nil => LValue::Nil,
            Lax::Val(v) => v.clone(),
            Lax::Arr(a) => LValue::Array(a.iter().map(ValueView::to_value).collect()),
            Lax::Obj(o) => {
                LValue::Object(o.iter().map(|(k, v)| (k.clone(), v.to_value())).collect())
            }
        }
    }
    fn as_scalar(&self) -> Option<liquid::model::ScalarCow<'_>> {
        match self {
            Lax::Val(v) => v.as_scalar(),
            _ => None,
        }
    }
    fn as_array(&self) -> Option<&dyn ArrayView> {
        match self {
            Lax::Val(v) => v.as_array(),
            Lax::Arr(_) => Some(self),
            _ => None,
        }
    }
    fn as_object(&self) -> Option<&dyn ObjectView> {
        match self {
            Lax::Val(_) | Lax::Arr(_) => None,
            _ => Some(self),
        }
    }
    fn is_nil(&self) -> bool {
        match self {
            Lax::Nil => true,
            Lax::Val(v) => v.is_nil(),
            Lax::Arr(_) | Lax::Obj(_) => false,
        }
    }
}

impl ArrayView for Lax {
    fn as_value(&self) -> &dyn ValueView {
        self
    }
    fn size(&self) -> i64 {
        self.items().len() as i64
    }
    fn values<'k>(&'k self) -> Box<dyn Iterator<Item = &'k dyn ValueView> + 'k> {
        Box::new(self.items().iter().map(|v| v as &dyn ValueView))
    }
    fn contains_key(&self, _index: i64) -> bool {
        true
    }
    fn get(&self, index: i64) -> Option<&dyn ValueView> {
        let items = self.items();
        // negative indexes count from the end
        let i = if index < 0 {
            index + items.len() as i64
        } else {
            index
        };
        Some(
            usize::try_from(i)
                .ok()
                .and_then(|i| items.get(i))
                .unwrap_or(&NIL),
        )
    }
    fn first(&self) -> Option<&dyn ValueView> {
        ArrayView::get(self, 0)
    }
    fn last(&self) -> Option<&dyn ValueView> {
        ArrayView::get(self, -1)
    }
}

impl ObjectView for Lax {
    fn as_value(&self) -> &dyn ValueView {
        self
    }
    fn size(&self) -> i64 {
        match self {
            Lax::Obj(o) => o.len() as i64,
            _ => 0,
        }
    }
    fn keys<'k>(&'k self) -> Box<dyn Iterator<Item = KStringCow<'k>> + 'k> {
        Box::new(self.entries().iter().map(|(k, _)| k.as_ref().into()))
    }
    fn values<'k>(&'k self) -> Box<dyn Iterator<Item = &'k dyn ValueView> + 'k> {
        Box::new(self.entries().iter().map(|(_, v)| v as &dyn ValueView))
    }
    fn iter<'k>(&'k self) -> Box<dyn Iterator<Item = (KStringCow<'k>, &'k dyn ValueView)> + 'k> {
        Box::new(
            self.entries()
                .iter()
                .map(|(k, v)| (k.as_ref().into(), v as &dyn ValueView)),
        )
    }
    fn contains_key(&self, _index: &str) -> bool {
        true
    }
    fn get<'s>(&'s self, index: &str) -> Option<&'s dyn ValueView> {
        match self.entries().iter().find(|(k, _)| k.as_str() == index) {
            Some((_, v)) => Some(v),
            // let liquid's built-in `size` apply
            None if index == "size" => None,
            None => Some(&NIL),
        }
    }
}

impl Lax {
    fn entries(&self) -> &[(KString, Lax)] {
        match self {
            Lax::Obj(o) => o,
            _ => &[],
        }
    }
    fn items(&self) -> &[Lax] {
        match self {
            Lax::Arr(a) => a,
            _ => &[],
        }
    }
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
    insecure_client_with(
        std::env::var("notification_proxy")
            .or_else(|_| std::env::var("NOTIFICATION_PROXY"))
            .ok(),
    )
}

fn insecure_client_with(proxy: Option<String>) -> anyhow::Result<reqwest::Client> {
    let mut b = reqwest::Client::builder().danger_accept_invalid_certs(true);
    if let Some(p) = proxy {
        let p = p
            .strip_prefix("socks://")
            .map(|rest| format!("socks5://{rest}"))
            .unwrap_or(p);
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

/// Required config value; error names the key.
pub fn cfg_req(config: &JsonMap, key: &str) -> anyhow::Result<String> {
    cfg_opt(config, key).ok_or_else(|| anyhow::anyhow!("{key} is required"))
}

/// Template of a provider whose "use template" switch is on. A missing or empty one is an error, as
/// upstream's `renderTemplate` fails on it, instead of an empty message being posted.
pub fn cfg_template(config: &JsonMap, key: &str) -> anyhow::Result<String> {
    cfg_opt(config, key).ok_or_else(|| anyhow::anyhow!("The message template is empty"))
}

/// JavaScript truthiness of a config value.
pub fn cfg_bool(config: &JsonMap, key: &str) -> bool {
    match config.get(key) {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(monitor: Option<Monitor>, heartbeat: Option<Heartbeat>) -> NotifyContext {
        NotifyContext {
            msg: "hello".into(),
            monitor,
            heartbeat,
            http: reqwest::Client::new(),
            base_url: None,
            timezone: "UTC".into(),
            last_down_time: None,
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
