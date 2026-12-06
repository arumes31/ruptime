//! Notification provider `Kook`. Upstream: server/notification-providers/kook.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

const BASE: &str = "https://www.kookapp.cn";

pub struct Kook;

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let data = json!({"target_id": config.get("kookGuildID"), "content": ctx.msg});
    let req = ctx
        .http
        .post(format!("{base}/api/v3/message/create"))
        .header(
            "Authorization",
            format!("Bot {}", cfg_str(config, "kookBotToken")),
        )
        .json(&data);
    nu::send(req).await?;
    Ok(nu::SENT.into())
}

#[async_trait]
impl Notifier for Kook {
    fn id(&self) -> &'static str {
        "Kook"
    }
    fn name(&self) -> &'static str {
        "Kook"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("kookBotToken", "Bot Token").required(),
            Field::text("kookGuildID", "Guild ID").required(),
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
    async fn test_and_down() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"kookBotToken": "bt", "kookGuildID": "g1"}));
        for ctx in [test_ctx(), down_ctx()] {
            assert_eq!(
                send_to(&m.url, &c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/api/v3/message/create")
        );
        assert_eq!(r[0].header("authorization"), "Bot bt");
        assert_eq!(
            r[0].json(),
            json!({"target_id": "g1", "content": "Test message"})
        );
        assert_eq!(r[1].json()["content"], "[My Site] [🔴 Down] beat msg");
    }
}
