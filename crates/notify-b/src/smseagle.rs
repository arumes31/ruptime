//! Notification provider `SMSEagle`. Upstream: server/notification-providers/smseagle.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_bool, cfg_str, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Smseagle;

const MSG_TYPES: &[(&str, &str)] = &[
    ("smseagle-sms", "Sms message (default)"),
    ("smseagle-ring", "Ring call"),
    ("smseagle-tts", "Text-to-speech call"),
    ("smseagle-tts-advanced", "Text-to-speech Advanced call"),
];

/// `smseagleApiType` values of each form variant; a config without the key is APIv1.
const V1: &[&str] = &["smseagle-apiv1", ""];
const V2: &[&str] = &["smseagle-apiv2"];

/// JS `String(value)`: missing values become "undefined".
fn js_string(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    }
}

/// JS `a ?? b` on a config value.
fn or_default(config: &JsonMap, key: &str, default: Value) -> Value {
    match config.get(key) {
        None | Some(Value::Null) => default,
        Some(v) => v.clone(),
    }
}

/// JS `Number(s)` as JSON (NaN serializes as null).
fn js_number(s: &str) -> Value {
    let t = s.trim();
    if t.is_empty() {
        return json!(0);
    }
    match t.parse::<f64>() {
        Ok(f) if f.fract() == 0.0 && f.abs() < 9e15 => json!(f as i64),
        Ok(f) => json!(f),
        Err(_) => Value::Null,
    }
}

async fn send_v1(config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let recipient_type = cfg_str(config, "smseagleRecipientType");
    let msg_type = cfg_str(config, "smseagleMsgType");
    let (mut send_method, mut kind, mut duration, mut voice_id) =
        ("undefined", "undefined", None, None);
    match recipient_type.as_str() {
        "smseagle-contact" => (kind, send_method) = ("contactname", "/send_tocontact"),
        "smseagle-group" => (kind, send_method) = ("groupname", "/send_togroup"),
        "smseagle-to" => {
            (kind, send_method) = ("to", "/send_sms");
            if msg_type != "smseagle-sms" {
                duration = Some(js_string(Some(&or_default(
                    config,
                    "smseagleDuration",
                    json!(10),
                ))));
                match msg_type.as_str() {
                    "smseagle-ring" => send_method = "/ring_call",
                    "smseagle-tts" => send_method = "/tts_call",
                    "smseagle-tts-advanced" => {
                        send_method = "/tts_adv_call";
                        voice_id = Some(if cfg_bool(config, "smseagleTtsModel") {
                            cfg_str(config, "smseagleTtsModel")
                        } else {
                            "1".into()
                        });
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    let mut url = url::Url::parse(&format!(
        "{}/http_api{send_method}",
        cfg_str(config, "smseagleUrl")
    ))?;
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("access_token", &js_string(config.get("smseagleToken")));
        q.append_pair(kind, &js_string(config.get("smseagleRecipient")));
        // upstream tests recipient_type here (never "smseagle-sms"), so encoding/priority never applied; msg_type is what was meant
        if msg_type.is_empty() || msg_type == "smseagle-sms" {
            q.append_pair(
                "unicode",
                if cfg_bool(config, "smseagleEncoding") {
                    "1"
                } else {
                    "0"
                },
            );
            q.append_pair(
                "highpriority",
                &js_string(Some(&or_default(config, "smseaglePriority", json!("0")))),
            );
        } else {
            q.append_pair("duration", duration.as_deref().unwrap_or("undefined"));
        }
        // upstream compares the recipient type with "smseagle-ring", so the message is always sent
        q.append_pair("message", &ctx.msg);
        if let Some(v) = &voice_id {
            q.append_pair("voice_id", v);
        }
    }
    let resp = send(
        ctx.http
            .get(url.as_str())
            .header("content-type", "application/x-www-form-urlencoded"),
    )
    .await?;
    let text = resp.text().await.unwrap_or_default();
    if !text.contains("OK") {
        anyhow::bail!("SMSEagle API returned error: {text}");
    }
    Ok(SENT.into())
}

async fn send_v2(config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let mut data = JsonMap::new();
    data.insert("text".into(), json!(ctx.msg));
    let encoding = if cfg_bool(config, "smseagleEncoding") {
        "unicode"
    } else {
        "standard"
    };
    data.insert("encoding".into(), json!(encoding));
    data.insert(
        "priority".into(),
        or_default(config, "smseaglePriority", json!(0)),
    );
    if cfg_bool(config, "smseagleRecipientContact") {
        let ids = cfg_str(config, "smseagleRecipientContact")
            .split(',')
            .map(js_number)
            .collect();
        data.insert("contacts".into(), Value::Array(ids));
    }
    if cfg_bool(config, "smseagleRecipientGroup") {
        let ids = cfg_str(config, "smseagleRecipientGroup")
            .split(',')
            .map(js_number)
            .collect();
        data.insert("groups".into(), Value::Array(ids));
    }
    if cfg_bool(config, "smseagleRecipientTo") {
        let to = cfg_str(config, "smseagleRecipientTo")
            .split(',')
            .map(|s| json!(s))
            .collect();
        data.insert("to".into(), Value::Array(to));
    }
    let mut endpoint = "/messages/sms";
    let msg_type = cfg_str(config, "smseagleMsgType");
    if msg_type != "smseagle-sms" {
        data.insert(
            "duration".into(),
            or_default(config, "smseagleDuration", json!(10)),
        );
        match msg_type.as_str() {
            "smseagle-ring" => endpoint = "/calls/ring",
            "smseagle-tts" => endpoint = "/calls/tts",
            "smseagle-tts-advanced" => {
                endpoint = "/calls/tts_advanced";
                data.insert(
                    "voice_id".into(),
                    or_default(config, "smseagleTtsModel", json!(1)),
                );
            }
            _ => {}
        }
    }
    let url = format!("{}/api/v2{endpoint}", cfg_str(config, "smseagleUrl"));
    let resp = send(
        ctx.http
            .post(&url)
            .header("access-token", cfg_str(config, "smseagleToken"))
            .json(&Value::Object(data)),
    )
    .await?;
    let status = resp.status().as_u16();
    let body: Value = resp.json().await.unwrap_or(Value::Null);
    let Some(items) = body.as_array() else {
        anyhow::bail!("SMSEagle API returned error: {body}");
    };
    let queued = items.iter().filter(|x| x["status"] == "queued").count();
    if status != 200 || queued == 0 {
        if items.is_empty() {
            anyhow::bail!("SMSEagle API returned an empty response");
        }
        anyhow::bail!("SMSEagle API returned error: {body}");
    }
    if queued < items.len() {
        return Ok(format!(
            "Sent {queued}/{} Messages Successfully.",
            items.len()
        ));
    }
    Ok(SENT.into())
}

#[async_trait]
impl Notifier for Smseagle {
    fn id(&self) -> &'static str {
        "SMSEagle"
    }
    fn name(&self) -> &'static str {
        "SMSEagle"
    }
    fn fields(&self) -> Vec<Field> {
        let mut fields = vec![
            Field::text("smseagleUrl", "Your SMSEagle device URL")
                .required()
                .placeholder("http://127.0.0.1"),
            Field::password("smseagleToken", "API Access token").required(),
            Field::select(
                "smseagleApiType",
                "API version",
                &[
                    (
                        "smseagle-apiv1",
                        "APIv1 (for existing projects and backward compatibility)",
                    ),
                    ("smseagle-apiv2", "APIv2 (recommended for new integrations)"),
                ],
            )
            .default_value("smseagle-apiv1")
            .help("Check documentation or APIv2 availability: https://www.smseagle.eu/api/"),
            Field::select(
                "smseagleRecipientType",
                "Recipient type",
                &[
                    ("smseagle-to", "Phone number(s)"),
                    ("smseagle-group", "Phonebook group name(s)"),
                    ("smseagle-contact", "Phonebook contact name(s)"),
                ],
            )
            .default_value("smseagle-to")
            .show_when("smseagleApiType", V1),
            Field::text(
                "smseagleRecipient",
                "Recipient(s) (multiple must be separated with comma)",
            )
            .required()
            .show_when("smseagleApiType", V1),
            Field::text("smseagleRecipientTo", "Phone number(s)")
                .help("Multiple must be separated with comma")
                .show_when("smseagleApiType", V2),
            Field::text("smseagleRecipientGroup", "Phonebook group ID(s)")
                .help("Multiple must be separated with comma")
                .show_when("smseagleApiType", V2),
            Field::text("smseagleRecipientContact", "Phonebook contact ID(s)")
                .help("Multiple must be separated with comma")
                .show_when("smseagleApiType", V2),
        ];
        let priority = Field::number(
            "smseaglePriority",
            "Message priority (0-9, highest priority = 9)",
        )
        .placeholder("0");
        let encoding = Field::bool("smseagleEncoding", "Send as Unicode (default=GSM-7)");
        // APIv1 shows them when `msgType === 'smseagle-sms' || recipientType !== 'smseagle-to'`:
        // two disjoint variants, plus the unconditional APIv2 one
        const NOT_SMS: &[&str] = &["smseagle-ring", "smseagle-tts", "smseagle-tts-advanced", ""];
        const NOT_TO: &[&str] = &["smseagle-group", "smseagle-contact", ""];
        for f in [priority.clone().required(), encoding.clone()] {
            fields.push(
                f.clone()
                    .show_when("smseagleApiType", V1)
                    .and_when("smseagleMsgType", &["smseagle-sms"]),
            );
            fields.push(
                f.show_when("smseagleApiType", V1)
                    .and_when("smseagleMsgType", NOT_SMS)
                    .and_when("smseagleRecipientType", NOT_TO),
            );
        }
        fields.push(priority.show_when("smseagleApiType", V2));
        fields.push(encoding.show_when("smseagleApiType", V2));
        // APIv1 shows the message type (and what depends on it) for phone numbers only
        let msg_type = Field::select("smseagleMsgType", "Message type", MSG_TYPES)
            .default_value("smseagle-sms");
        let duration = Field::number("smseagleDuration", "Duration (in seconds)").placeholder("10");
        let tts_model = Field::number("smseagleTtsModel", "Text-to-speech model ID")
            .required()
            .placeholder("1");
        const CALLS: &[&str] = &["smseagle-ring", "smseagle-tts", "smseagle-tts-advanced"];
        const TTS_ADV: &[&str] = &["smseagle-tts-advanced"];
        for (api, extra) in [(V1, Some(&["smseagle-to"][..])), (V2, None)] {
            let cond = |f: Field| {
                let f = f.show_when("smseagleApiType", api);
                match extra {
                    Some(to) => f.and_when("smseagleRecipientType", to),
                    None => f,
                }
            };
            fields.push(cond(msg_type.clone()));
            fields.push(cond(duration.clone()).and_when("smseagleMsgType", CALLS));
            fields.push(cond(tts_model.clone()).and_when("smseagleMsgType", TTS_ADV));
        }
        fields
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        match cfg_str(config, "smseagleApiType").as_str() {
            "smseagle-apiv1" => send_v1(config, ctx).await,
            "smseagle-apiv2" => send_v2(config, ctx).await,
            // upstream returns undefined (no request) for an unknown API type
            _ => Ok(String::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn v1_sms() {
        let m = mock(200, "OK;ID=[1]").await;
        let c = cfg(
            json!({"smseagleApiType": "smseagle-apiv1", "smseagleUrl": m.url, "smseagleToken": "tok",
            "smseagleRecipientType": "smseagle-to", "smseagleRecipient": "123", "smseagleMsgType": "smseagle-sms", "smseagleEncoding": true}),
        );
        assert_eq!(
            Smseagle.send(&c, &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("GET", "/http_api/send_sms"));
        let q = r.query();
        assert_eq!(q[0], ("access_token".into(), "tok".into()));
        assert_eq!(q[1], ("to".into(), "123".into()));
        assert_eq!(q[2], ("unicode".into(), "1".into()));
        assert_eq!(q[3], ("highpriority".into(), "0".into()));
        assert_eq!(
            q[4],
            (
                "message".into(),
                "[My Site] [🔴 Down] connection refused".into()
            )
        );
    }

    #[tokio::test]
    async fn v1_tts_advanced_and_error() {
        let m = mock(200, "Invalid token").await;
        let c = cfg(
            json!({"smseagleApiType": "smseagle-apiv1", "smseagleUrl": m.url, "smseagleToken": "tok",
            "smseagleRecipientType": "smseagle-to", "smseagleRecipient": "123", "smseagleMsgType": "smseagle-tts-advanced"}),
        );
        let e = Smseagle
            .send(&c, &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some("SMSEagle API returned error: Invalid token")
        );
        let r = m.one();
        assert_eq!(r.path(), "/http_api/tts_adv_call");
        assert!(r.query().contains(&("duration".into(), "10".into())));
        assert!(r.query().contains(&("voice_id".into(), "1".into())));
    }

    #[tokio::test]
    async fn v2_sms() {
        let m = mock(200, r#"[{"status":"queued"},{"status":"error"}]"#).await;
        let c = cfg(
            json!({"smseagleApiType": "smseagle-apiv2", "smseagleUrl": m.url, "smseagleToken": "tok",
            "smseagleRecipientTo": "1,2", "smseagleRecipientContact": "3, 4", "smseagleMsgType": "smseagle-sms",
            "smseagleEncoding": true}),
        );
        let ok = Smseagle.send(&c, &ctx_test()).await.ok();
        assert_eq!(ok.as_deref(), Some("Sent 1/2 Messages Successfully."));
        let r = m.one();
        assert_eq!(
            (r.method.as_str(), r.path()),
            ("POST", "/api/v2/messages/sms")
        );
        assert_eq!(r.header("access-token"), "tok");
        assert_eq!(
            r.json(),
            json!({"text": "ruptime Testing", "encoding": "unicode", "priority": 0, "contacts": [3, 4], "to": ["1", "2"]})
        );
    }

    #[tokio::test]
    async fn v2_ring_empty() {
        let m = mock(200, "[]").await;
        let c = cfg(
            json!({"smseagleApiType": "smseagle-apiv2", "smseagleUrl": m.url, "smseagleToken": "tok",
            "smseagleMsgType": "smseagle-ring", "smseagleDuration": 5}),
        );
        let e = Smseagle
            .send(&c, &ctx_up())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some("SMSEagle API returned an empty response")
        );
        let r = m.one();
        assert_eq!(r.path(), "/api/v2/calls/ring");
        assert_eq!(r.json()["duration"], 5);
    }
}
