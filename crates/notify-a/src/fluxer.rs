//! Notification provider `fluxer`. Upstream: server/notification-providers/fluxer.js
//! Same webhook format as Discord without threads, flags and embed timestamps.
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};

use crate::discord::{Flavor, format_options, send_webhook};

pub struct Fluxer;

#[async_trait]
impl Notifier for Fluxer {
    fn id(&self) -> &'static str {
        "fluxer"
    }
    fn name(&self) -> &'static str {
        "Fluxer"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("fluxerWebhookUrl", "Fluxer Webhook URL").required(),
            Field::text("fluxerUsername", "Bot Display Name").placeholder("ruptime"),
            Field::text("fluxerPrefixMessage", "Prefix Custom Message").placeholder("Hello @everyone is…"),
            Field::select("fluxerMessageFormat", "Message Format", &format_options()).default_value("normal"),
            Field::textarea("fluxerMessageTemplate", "Message Template")
                .help(
                    "If enabled, the message will be sent using a custom template (LiquidJS). Leave blank to use the default ruptime format.",
                )
                .show_when("fluxerMessageFormat", &["custom"]),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        send_webhook(
            &Flavor {
                prefix: "fluxer",
                discord: false,
            },
            config,
            ctx,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;
    use serde_json::json;

    #[tokio::test]
    async fn test_and_down() {
        let m = mock(200, r#"{"avatar": "x"}"#).await;
        let c = cfg(
            json!({"fluxerWebhookUrl": format!("{}/webhooks/1", m.url), "fluxerUsername": "Bot",
            "discordChannelType": "postToThread", "threadId": "5", "fluxerPrefixMessage": "hi"}),
        );
        assert_eq!(
            Fluxer.send(&c, &test_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        Fluxer.send(&c, &down_ctx()).await.ok();
        let p: Vec<_> = m
            .requests()
            .into_iter()
            .filter(|r| r.method == "POST")
            .collect();
        assert_eq!(p[0].uri, "/webhooks/1");
        assert_eq!(
            p[0].json(),
            json!({"username": "Bot", "content": "Test message"})
        );
        let d = p[1].json();
        assert_eq!(d["content"], "hi");
        assert!(d["embeds"][0].get("timestamp").is_none());
        assert_eq!(d["embeds"][0]["fields"][2]["value"], "<t:1700000000:F>");
    }
}
