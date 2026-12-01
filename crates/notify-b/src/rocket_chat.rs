//! Notification provider `rocket.chat`. Upstream: server/notification-providers/rocket-chat.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::notify_util::{SENT, cfg_str, is_down, post_json};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::{copy_keys, local_time, monitor_url};

pub struct RocketChat;

#[async_trait]
impl Notifier for RocketChat {
    fn id(&self) -> &'static str {
        "rocket.chat"
    }
    fn name(&self) -> &'static str {
        "Rocket.Chat"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("rocketwebhookURL", "Webhook URL").required(),
            Field::text("rocketusername", "Username"),
            Field::text("rocketiconemo", "Icon Emoji"),
            Field::text("rocketchannel", "Channel Name"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let url = cfg_str(config, "rocketwebhookURL");
        let mut data = JsonMap::new();
        data.insert("text".into(), json!(ctx.msg));
        let keys = [
            ("channel", "rocketchannel"),
            ("username", "rocketusername"),
            ("icon_emoji", "rocketiconemo"),
        ];
        copy_keys(&mut data, config, &keys);
        if let Some((tz, local)) = local_time(ctx) {
            data.insert("text".into(), json!("Uptime Kuma Alert"));
            let mut att = json!({
                "title": format!("Uptime Kuma Alert *Time ({tz})*\n{local}"),
                "text": format!("*Message*\n{}", ctx.msg),
                "color": if is_down(ctx) { "#ff0000" } else { "#32cd32" },
            });
            if let Some(link) = monitor_url(ctx) {
                att["title_link"] = json!(link);
            }
            data.insert("attachments".into(), json!([att]));
            // shortcut: upstream moves the deprecated `rocketbutton` URL into the primaryBaseURL setting; no
            // settings access here, left to the server.
        }
        post_json(&ctx.http, &url, &Value::Object(data)).await?;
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
        let c =
            cfg(json!({"rocketwebhookURL": format!("{}/hooks/x", m.url), "rocketchannel": "#a"}));
        assert_eq!(
            RocketChat.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/hooks/x"));
        assert_eq!(
            r.json(),
            json!({"text": "Uptime Kuma Testing", "channel": "#a"})
        );
    }

    #[tokio::test]
    async fn down_and_up() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"rocketwebhookURL": format!("{}/h", m.url)}));
        RocketChat.send(&c, &ctx_down()).await.ok();
        RocketChat.send(&c, &ctx_up()).await.ok();
        let r = m.reqs();
        assert_eq!(
            r[0].json(),
            json!({"text": "Uptime Kuma Alert", "attachments": [{
                "title": "Uptime Kuma Alert *Time (UTC)*\n2026-01-02 03:04:05",
                "text": "*Message*\n[My Site] [🔴 Down] connection refused",
                "color": "#ff0000",
                "title_link": "https://kuma.example/dashboard/7",
            }]})
        );
        assert_eq!(r[1].json()["attachments"][0]["color"], "#32cd32");
    }
}
