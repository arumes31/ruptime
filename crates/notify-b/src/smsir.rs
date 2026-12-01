//! Notification provider `smsir`. Upstream: server/notification-providers/smsir.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_str, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::api;

pub struct Smsir;

/// SMS.IR limits the template parameter length (counted in UTF-16 units, like JS `length`).
const MAX_MESSAGE_LENGTH: usize = 20;

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

/// Upstream shortening: drop whitespace, then truncate with "...".
fn shorten(msg: &str) -> String {
    let mut msg = msg.to_string();
    if utf16_len(&msg) > MAX_MESSAGE_LENGTH {
        msg.retain(|c| !c.is_whitespace());
    }
    if utf16_len(&msg) > MAX_MESSAGE_LENGTH {
        let head: Vec<u16> = msg
            .encode_utf16()
            .take(MAX_MESSAGE_LENGTH - 1 - 3)
            .collect();
        msg = String::from_utf16_lossy(&head) + "...";
    }
    msg
}

/// `09xxxxxxxxx` -> `9xxxxxxxxx`.
fn format_mobile(m: &str) -> &str {
    if m.len() == 11 && m.starts_with("09") && m.bytes().all(|b| b.is_ascii_digit()) {
        &m[1..]
    } else {
        m
    }
}

/// JS `parseInt(s)` as JSON (NaN serializes as null).
fn parse_int(s: &str) -> Value {
    let t = s.trim_start();
    let (sign, rest) = match t.strip_prefix('-') {
        Some(r) => (-1, r),
        None => (1, t.strip_prefix('+').unwrap_or(t)),
    };
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits
        .parse::<i64>()
        .map(|n| json!(sign * n))
        .unwrap_or(Value::Null)
}

#[async_trait]
impl Notifier for Smsir {
    fn id(&self) -> &'static str {
        "smsir"
    }
    fn name(&self) -> &'static str {
        "SMS.IR"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("smsirApiKey", "API Key").required(),
            Field::text("smsirNumber", "Recipient Numbers")
                .required()
                .placeholder("9123456789,09987654321"),
            Field::text("smsirTemplate", "Template ID")
                .required()
                .placeholder("12345")
                .help("Your template must contain an #uptkumaalert# field."),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let url = api("https://api.sms.ir/v1/send/verify");
        let msg = shorten(&ctx.msg);
        let template = parse_int(&cfg_str(config, "smsirTemplate"));
        for mobile in cfg_str(config, "smsirNumber").split(',') {
            let body = json!({
                "mobile": format_mobile(mobile),
                "templateId": template,
                "parameters": [{"name": "uptkumaalert", "value": msg}],
            });
            let req = ctx
                .http
                .post(&url)
                .header("accept", "application/json")
                .header("x-api-key", cfg_str(config, "smsirApiKey"))
                .json(&body);
            // upstream never awaits these requests (the map callback returns nothing), so failures are not reported
            if let Err(e) = send(req).await {
                tracing::debug!("smsir: {e}");
            }
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[test]
    fn shortening() {
        assert_eq!(shorten("short msg"), "short msg");
        assert_eq!(shorten("[a] [b] c d e f g h i"), "[a][b]cdefghi");
        assert_eq!(
            shorten("[My Site] [🔴 Down] connection refused"),
            "[MySite][🔴Down]..."
        );
    }

    #[tokio::test]
    async fn sends_one_request_per_mobile() {
        let m = mock(200, r#"{"status":1}"#).await;
        let c = cfg(
            json!({"smsirApiKey": "k", "smsirNumber": "09123456789,9987654321", "smsirTemplate": "123"}),
        );
        assert_eq!(
            Smsir.send(&c, &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.reqs();
        assert_eq!(r.len(), 2);
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/v1/send/verify")
        );
        assert_eq!(r[0].header("x-api-key"), "k");
        assert_eq!(r[0].header("accept"), "application/json");
        assert_eq!(
            r[0].json(),
            json!({"mobile": "9123456789", "templateId": 123,
                "parameters": [{"name": "uptkumaalert", "value": "[MySite][🔴Down]..."}]})
        );
        assert_eq!(r[1].json()["mobile"], "9987654321");
    }

    #[tokio::test]
    async fn errors_are_swallowed_like_upstream() {
        let _m = mock(500, "{}").await;
        let c = cfg(json!({"smsirApiKey": "k", "smsirNumber": "1", "smsirTemplate": "x"}));
        assert_eq!(
            Smsir.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
    }
}
