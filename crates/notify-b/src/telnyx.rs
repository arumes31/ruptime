//! Notification provider `telnyx`. Upstream: server/notification-providers/telnyx.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_bool, cfg_str, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::{api, copy_keys};

pub struct Telnyx;

#[async_trait]
impl Notifier for Telnyx {
    fn id(&self) -> &'static str {
        "telnyx"
    }
    fn name(&self) -> &'static str {
        "Telnyx"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("telnyxApiKey", "API Key (V2)")
                .required()
                .help("Your Telnyx V2 API key from the Telnyx Portal under API Keys"),
            Field::text("telnyxPhoneNumber", "From Number").required().placeholder("+15551234567").help(
                "Your Telnyx phone number to send from (must be registered in your Telnyx account, e.g. +15551234567)",
            ),
            Field::text("telnyxToNumber", "To Number")
                .required()
                .placeholder("+15559876543")
                .help("The destination phone number to receive SMS notifications (e.g. +15559876543)"),
            Field::text("telnyxMessagingProfileId", "Messaging Profile ID (optional)")
                .help("Optionally associate a Telnyx Messaging Profile to control sender settings and features"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let mut data = JsonMap::new();
        copy_keys(
            &mut data,
            config,
            &[("from", "telnyxPhoneNumber"), ("to", "telnyxToNumber")],
        );
        data.insert("text".into(), json!(ctx.msg));
        if cfg_bool(config, "telnyxMessagingProfileId") {
            copy_keys(
                &mut data,
                config,
                &[("messaging_profile_id", "telnyxMessagingProfileId")],
            );
        }
        let req = ctx
            .http
            .post(api("https://api.telnyx.com/v2/messages"))
            .header(
                "authorization",
                format!("Bearer {}", cfg_str(config, "telnyxApiKey")),
            )
            .json(&Value::Object(data));
        send(req).await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn sends_sms() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"telnyxApiKey": "KEY", "telnyxPhoneNumber": "+1555", "telnyxToNumber": "+1666",
            "telnyxMessagingProfileId": "p1"}),
        );
        assert_eq!(
            Telnyx.send(&c, &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/v2/messages"));
        assert_eq!(r.header("authorization"), "Bearer KEY");
        assert_eq!(r.header("content-type"), "application/json");
        assert_eq!(
            r.json(),
            json!({"from": "+1555", "to": "+1666", "text": "[My Site] [🔴 Down] connection refused", "messaging_profile_id": "p1"})
        );
    }
}
