//! Notification provider `bale`. Upstream: server/notification-providers/bale.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Bale;

const BASE: &str = "https://tapi.bale.ai";

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let url = format!("{base}/bot{}/sendMessage", cfg_str(config, "baleBotToken"));
    let body = json!({"chat_id": config.get("baleChatID"), "text": ctx.msg});
    nu::post_json(&ctx.http, &url, &body).await?;
    Ok(nu::SENT.into())
}

#[async_trait]
impl Notifier for Bale {
    fn id(&self) -> &'static str {
        "bale"
    }
    fn name(&self) -> &'static str {
        "Bale"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("baleBotToken", "Bot Token").required(),
            Field::text("baleChatID", "Chat ID").required(),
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
    async fn sends_message() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"baleBotToken": "tok", "baleChatID": "123"}));
        for ctx in [test_ctx(), up_ctx()] {
            assert_eq!(
                send_to(&m.url, &c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/bottok/sendMessage")
        );
        assert_eq!(r[0].header("content-type"), "application/json");
        assert_eq!(
            r[0].json(),
            json!({"chat_id": "123", "text": "Test message"})
        );
        assert_eq!(r[1].json()["text"], "[My Site] [✅ Up] beat msg");
    }
}
