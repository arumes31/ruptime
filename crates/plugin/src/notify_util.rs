//! Shared helpers for notification providers. OWNER: notify-a agent.
//! Port of upstream server/notification-providers/notification-provider.js helpers.
#![expect(
    deprecated,
    reason = "liquid's ObjectView/ValueView traits are defined over its deprecated kstring aliases"
)]

use std::fmt::Write as _;

use liquid::ObjectView;
use liquid::model::{DisplayCow, KString, KStringCow, State, Value as LValue, ValueView};
use reqwest::{RequestBuilder, Response};
use ruptime_core::{Heartbeat, JsonMap, Monitor, Status};
use serde_json::{Value, json};

use crate::NotifyContext;

/// Success message every upstream provider returns.
pub const SENT: &str = "Sent Successfully.";

/// Upstream `extractAddress`: the human-readable target of a monitor.
/// The server's icon for providers that show an avatar: `<Primary Base URL>/icon.png`, when that setting is set.
pub fn icon_url(ctx: &NotifyContext) -> Option<String> {
    ctx.base_url
        .as_deref()
        .filter(|b| !b.is_empty())
        .map(|b| format!("{}/icon.png", b.trim_end_matches('/')))
}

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

/// Upstream `monitorJSON` shape: type-specific config keys at top level plus the common columns
/// under upstream's names (`maxretries`, `retryInterval`, `ignoreTls`, ...).
pub fn monitor_json(m: &Monitor) -> Value {
    let mut o = m.config.clone();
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
        "pushToken": m.push_token,
        "notificationIDList": m.notification_ids,
        "tags": tags,
        "path": m.path_name.as_deref().map(|p| p.split(" / ").collect::<Vec<_>>()),
        "pathName": m.path_name.clone().unwrap_or_else(|| m.name.clone()),
    });
    if let Value::Object(c) = common {
        o.extend(c);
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

/// Lenient liquid value: objects (and nil) answer every key, missing ones with nil, like LiquidJS.
/// shortcut: objects inside arrays stay strict; wrap arrays too if templates need `list[0].missing`.
#[derive(Debug)]
enum Lax {
    Nil,
    Val(LValue),
    Obj(Vec<(KString, Lax)>),
}

static NIL: Lax = Lax::Nil;

impl Lax {
    fn from_json(v: Value) -> anyhow::Result<Lax> {
        Ok(match v {
            Value::Null => Lax::Nil,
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
            Lax::Obj(_) => "object",
        }
    }
    fn query_state(&self, state: State) -> bool {
        match self {
            Lax::Nil => LValue::Nil.query_state(state),
            Lax::Val(v) => v.query_state(state),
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
    fn as_array(&self) -> Option<&dyn liquid::model::ArrayView> {
        match self {
            Lax::Val(v) => v.as_array(),
            _ => None,
        }
    }
    fn as_object(&self) -> Option<&dyn ObjectView> {
        match self {
            Lax::Val(_) => None,
            _ => Some(self),
        }
    }
    fn is_nil(&self) -> bool {
        match self {
            Lax::Nil => true,
            Lax::Val(v) => v.is_nil(),
            Lax::Obj(_) => false,
        }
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
        assert!(
            cfg_bool(&c, "t") && cfg_bool(&c, "a") && !cfg_bool(&c, "b") && !cfg_bool(&c, "zz")
        );
    }
}
