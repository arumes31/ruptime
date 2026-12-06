//! Notification provider `promosms`. Upstream: server/notification-providers/promosms.js
use base64::Engine as _;
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_bool, cfg_str, json_body, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::{api, copy_keys};

pub struct Promosms;

/// JS `Number(v)` for a form value; `NaN` serializes as `null`.
fn js_number(v: Option<&Value>) -> Value {
    match v {
        None => Value::Null,
        Some(Value::Null) => json!(0),
        Some(Value::Number(n)) => Value::Number(n.clone()),
        Some(Value::Bool(b)) => json!(u8::from(*b)),
        Some(Value::String(s)) if s.trim().is_empty() => json!(0),
        Some(Value::String(s)) => match s.trim().parse::<i64>() {
            Ok(i) => json!(i),
            Err(_) => s
                .trim()
                .parse::<f64>()
                .ok()
                .and_then(serde_json::Number::from_f64)
                .map_or(Value::Null, Value::Number),
        },
        Some(_) => Value::Null,
    }
}

#[async_trait]
impl Notifier for Promosms {
    fn id(&self) -> &'static str {
        "promosms"
    }
    fn name(&self) -> &'static str {
        "PromoSMS"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("promosmsLogin", "API Login Name").required(),
            Field::password("promosmsPassword", "API Password").required(),
            Field::select(
                "promosmsSMSType",
                "SMS Type",
                &[
                    (
                        "0",
                        "SMS FLASH - Message will automatically show on recipient device. Limited only to Polish recipients.",
                    ),
                    (
                        "1",
                        "SMS ECO - cheap but slow and often overloaded. Limited only to Polish recipients.",
                    ),
                    (
                        "3",
                        "SMS FULL - Premium tier of SMS, You can use your Sender Name (You need to register name first). Reliable for alerts.",
                    ),
                    (
                        "4",
                        "SMS SPEED - Highest priority in system. Very quick and reliable but costly (about twice of SMS FULL price).",
                    ),
                ],
            ),
            Field::text(
                "promosmsPhoneNumber",
                "Phone number (for Polish recipient You can skip area codes)",
            )
            .required(),
            Field::text(
                "promosmsSenderName",
                "SMS Sender Name : Pre-registred name or one of defaults: InfoSMS, SMS Info, MaxSMS, INFO, SMS",
            ),
            Field::bool("promosmsAllowLongSMS", "Allow long SMS"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let long = config
            .get("promosmsAllowLongSMS")
            .cloned()
            .unwrap_or(json!(false));
        let clean: String = ctx.msg.chars().filter(char::is_ascii).collect();
        let text: String = clean
            .chars()
            .take(if cfg_bool(config, "promosmsAllowLongSMS") {
                639
            } else {
                159
            })
            .collect();
        let auth = base64::engine::general_purpose::STANDARD.encode(format!(
            "{}:{}",
            cfg_str(config, "promosmsLogin"),
            cfg_str(config, "promosmsPassword")
        ));
        let mut data = JsonMap::new();
        data.insert(
            "recipients".into(),
            json!([config.get("promosmsPhoneNumber")]),
        );
        data.insert("text".into(), json!(text));
        data.insert("long-sms".into(), long);
        data.insert("type".into(), js_number(config.get("promosmsSMSType")));
        copy_keys(&mut data, config, &[("sender", "promosmsSenderName")]);
        let resp = send(
            ctx.http
                .post(api("https://promosms.com/api/rest/v3_2/sms"))
                .header("Authorization", format!("Basic {auth}"))
                .header("Accept", "text/json")
                .json(&Value::Object(data)),
        )
        .await?;
        let status = json_body(resp).await?.pointer("/response/status").cloned();
        if status != Some(json!(0)) {
            let shown = match status {
                None => "undefined".to_string(),
                Some(Value::String(s)) => s,
                Some(v) => v.to_string(),
            };
            anyhow::bail!("Something gone wrong. Api returned {shown}.");
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    fn conf() -> JsonMap {
        cfg(
            json!({"promosmsLogin": "l", "promosmsPassword": "p", "promosmsPhoneNumber": "48123", "promosmsSMSType": "3",
            "promosmsSenderName": "INFO"}),
        )
    }

    #[tokio::test]
    async fn down() {
        let m = mock(200, r#"{"response":{"status":0}}"#).await;
        assert_eq!(
            Promosms.send(&conf(), &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!(
            (r.method.as_str(), r.path()),
            ("POST", "/api/rest/v3_2/sms")
        );
        assert_eq!(r.header("authorization"), "Basic bDpw");
        assert_eq!(r.header("accept"), "text/json");
        assert_eq!(
            r.json(),
            json!({"recipients": ["48123"], "text": "[My Site] [ Down] connection refused", "long-sms": false, "type": 3,
                "sender": "INFO"})
        );
    }

    #[tokio::test]
    async fn api_error_and_truncation() {
        let m = mock(200, r#"{"response":{"status":1001}}"#).await;
        let mut ctx = ctx_test();
        ctx.msg = "x".repeat(200);
        let e = Promosms
            .send(&conf(), &ctx)
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some("Something gone wrong. Api returned 1001.")
        );
        assert_eq!(m.one().json()["text"].as_str().map(str::len), Some(159));
    }

    #[test]
    fn number() {
        assert_eq!(js_number(None), Value::Null);
        assert_eq!(js_number(Some(&json!("4"))), json!(4));
        assert_eq!(js_number(Some(&json!("x"))), Value::Null);
    }
}
