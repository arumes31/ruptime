//! Notification provider `ClickUp`. Upstream: server/notification-providers/clickup.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_bool, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Clickup;

const BASE: &str = "https://api.clickup.com";

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let mut content = ctx.msg.clone();
    if let Some(h) = &ctx.heartbeat {
        let hb = nu::heartbeat_json(h, ctx);
        content.push_str(&format!(
            "\n\n**Time ({}):** {}",
            hb["timezone"].as_str().unwrap_or_default(),
            hb["localDateTime"].as_str().unwrap_or_default()
        ));
    }
    let address = nu::extract_address(ctx.monitor.as_ref());
    if !address.is_empty() && !cfg_bool(config, "clickupDisableUrl") {
        content.push_str(&format!("\n**Address:** {address}"));
    }
    let url = format!(
        "{base}/api/v3/workspaces/{}/chat/channels/{}/messages",
        cfg_str(config, "clickupWorkspaceId"),
        cfg_str(config, "clickupChannelId")
    );
    let body = json!({"type": "message", "content": content, "content_format": "text/md"});
    nu::send(
        ctx.http
            .post(url)
            .header("Authorization", cfg_str(config, "clickupToken"))
            .json(&body),
    )
    .await?;
    Ok(nu::SENT.into())
}

#[async_trait]
impl Notifier for Clickup {
    fn id(&self) -> &'static str {
        "ClickUp"
    }
    fn name(&self) -> &'static str {
        "ClickUp"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("clickupToken", "ClickUp API Token").required(),
            Field::text("clickupWorkspaceId", "ClickUp Workspace ID").required(),
            Field::text("clickupChannelId", "ClickUp Channel ID").required(),
            Field::bool("clickupDisableUrl", "Disable URL in Notification"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        send_to(BASE, config, ctx).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn sends_chat_message() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"clickupToken": "pk_1", "clickupWorkspaceId": "w", "clickupChannelId": "ch"}),
        );
        for ctx in [test_ctx(), down_ctx()] {
            assert_eq!(
                send_to(&m.url, &c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/api/v3/workspaces/w/chat/channels/ch/messages")
        );
        assert_eq!(r[0].header("authorization"), "pk_1");
        assert_eq!(
            r[0].json(),
            json!({"type": "message", "content": "Test message", "content_format": "text/md"})
        );
        assert_eq!(
            r[1].json()["content"],
            "[My Site] [🔴 Down] beat msg\n\n**Time (UTC):** 2023-11-14 22:13:20\n**Address:** https://example.com"
        );
    }
}
