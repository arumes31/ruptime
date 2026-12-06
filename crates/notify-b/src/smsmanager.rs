//! Notification provider `SMSManager`. Upstream: server/notification-providers/smsmanager.js
use std::fmt::Write as _;

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_str, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};

use crate::util::api;

pub struct Smsmanager;

/// JS `encodeURIComponent`.
fn encode_uri_component(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out
}

#[async_trait]
impl Notifier for Smsmanager {
    fn id(&self) -> &'static str {
        "SMSManager"
    }
    fn name(&self) -> &'static str {
        "SmsManager (smsmanager.cz)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("smsmanagerApiKey", "API Key").help("SMSManager API Docs: https://smsmanager.cz/api/http#send"),
            Field::text("numbers", "Recipients").help("You can divide numbers with , or ;"),
            Field::select("messageType", "Gateway Type", &[("economy", "Economy"), ("lowcost", "Lowcost"), ("high", "High")])
                .help("Check SMSManager prices at https://smsmanager.cz/rozesilani-sms/ceny/ceska-republika/"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let message: String = ctx.msg.chars().filter(char::is_ascii).collect();
        let query = [
            ("apikey", cfg_str(config, "smsmanagerApiKey")),
            ("message", message),
            ("number", cfg_str(config, "numbers")),
            ("gateway", cfg_str(config, "messageType")),
        ]
        .iter()
        .map(|(k, v)| format!("{k}={}", encode_uri_component(v)))
        .collect::<Vec<_>>()
        .join("&");
        send(ctx.http.get(format!(
            "{}?{query}",
            api("https://http-api.smsmanager.cz/Send")
        )))
        .await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use serde_json::json;

    fn param(r: &crate::testutil::Req, k: &str) -> String {
        r.query()
            .into_iter()
            .find(|(n, _)| n == k)
            .map(|(_, v)| v)
            .unwrap_or_default()
    }

    // upstream test-smsmanager.js
    #[tokio::test]
    async fn passes_the_configured_gateway_type() {
        let m = mock(200, "OK").await;
        let c = cfg(
            json!({"smsmanagerApiKey": "key", "numbers": "420777123456", "messageType": "economy"}),
        );
        let ctx = ruptime_plugin::NotifyContext {
            msg: "Test".into(),
            ..ctx_test()
        };
        assert_eq!(Smsmanager.send(&c, &ctx).await.ok().as_deref(), Some(SENT));
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("GET", "/Send"));
        assert_eq!(param(&r, "gateway"), "economy");
    }

    #[tokio::test]
    async fn keeps_special_characters_in_message_and_number() {
        let m = mock(200, "OK").await;
        let c = cfg(
            json!({"smsmanagerApiKey": "key", "numbers": "+420777123456", "messageType": "high"}),
        );
        let ctx = ruptime_plugin::NotifyContext {
            msg: "[R&D API] [🔴 Down] Error #5: 100% packet loss".into(),
            ..ctx_test()
        };
        Smsmanager.send(&c, &ctx).await.ok();
        let r = m.one();
        assert_eq!(
            param(&r, "message"),
            "[R&D API] [ Down] Error #5: 100% packet loss"
        );
        assert_eq!(param(&r, "number"), "+420777123456");
        assert!(r.uri.contains("number=%2B420777123456"));
    }
}
