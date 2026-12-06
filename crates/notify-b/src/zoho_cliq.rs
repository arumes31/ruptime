//! Notification provider `ZohoCliq`. Upstream: server/notification-providers/zoho-cliq.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_str, extract_address, post_json, status};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct ZohoCliq;

/// Upstream `_notificationPayloadFactory` joined with newlines.
fn text(status: Option<Status>, message: &str, name: &str, url: &str) -> String {
    let mut lines = vec![match status {
        Some(Status::Down) => format!("🔴 [{name}] went down\n"),
        Some(Status::Up) => format!("### ✅ [{name}] is back online\n"),
        _ => "Notification\n".into(),
    }];
    lines.push(format!("*Description:* {message}"));
    if !url.is_empty() && url != "https://" {
        lines.push(format!("*URL:* {url}"));
    }
    lines.join("\n")
}

#[async_trait]
impl Notifier for ZohoCliq {
    fn id(&self) -> &'static str {
        "ZohoCliq"
    }
    fn name(&self) -> &'static str {
        "ZohoCliq"
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::text("webhookUrl", "Webhook URL").required()]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let body = match &ctx.heartbeat {
            None => text(None, &ctx.msg, "", ""),
            Some(hb) => text(
                status(ctx),
                if hb.msg.is_empty() { "N/A" } else { &hb.msg },
                ctx.monitor
                    .as_ref()
                    .map(|m| m.name.as_str())
                    .unwrap_or("undefined"),
                &extract_address(ctx.monitor.as_ref()),
            ),
        };
        post_json(
            &ctx.http,
            &cfg_str(config, "webhookUrl"),
            &json!({"text": body}),
        )
        .await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn test_message() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"webhookUrl": format!("{}/api/v2/channelsbyname/x/message", m.url)}));
        assert_eq!(
            ZohoCliq.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!(
            (r.method.as_str(), r.path()),
            ("POST", "/api/v2/channelsbyname/x/message")
        );
        assert_eq!(
            r.json(),
            json!({"text": "Notification\n\n*Description:* ruptime Testing"})
        );
    }

    #[tokio::test]
    async fn down_and_up() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"webhookUrl": m.url}));
        ZohoCliq.send(&c, &ctx_down()).await.ok();
        ZohoCliq.send(&c, &ctx_up()).await.ok();
        let r = m.reqs();
        assert_eq!(
            r[0].json()["text"],
            "🔴 [My Site] went down\n\n*Description:* connection refused\n*URL:* https://example.com"
        );
        assert_eq!(
            r[1].json()["text"],
            "### ✅ [My Site] is back online\n\n*Description:* 200 - OK\n*URL:* https://example.com"
        );
    }
}
