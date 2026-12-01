//! Notification provider `pumble`. Upstream: server/notification-providers/pumble.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_str, is_up, post_json};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Pumble;

#[async_trait]
impl Notifier for Pumble {
    fn id(&self) -> &'static str {
        "pumble"
    }
    fn name(&self) -> &'static str {
        "Pumble"
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::url("webhookURL", "Webhook URL").required()]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let attachment = match (&ctx.monitor, &ctx.heartbeat) {
            (None, None) => {
                json!({"title": "ruptime Alert", "text": ctx.msg, "color": "#5BDD8B"})
            }
            (m, h) => {
                let up = is_up(ctx);
                let name = m.as_ref().map(|m| m.name.as_str()).unwrap_or("undefined");
                let msg = h.as_ref().map(|h| {
                    if h.msg.is_empty() {
                        "N/A"
                    } else {
                        h.msg.as_str()
                    }
                });
                json!({
                    "title": format!("{name} is {}", if up { "up" } else { "down" }),
                    "text": msg,
                    "color": if up { "#5BDD8B" } else { "#DC3645" },
                })
            }
        };
        post_json(
            &ctx.http,
            &cfg_str(config, "webhookURL"),
            &json!({"attachments": [attachment]}),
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
    async fn test_down_up() {
        let m = mock(200, "ok").await;
        let c = cfg(json!({"webhookURL": format!("{}/wh", m.url)}));
        assert_eq!(
            Pumble.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        Pumble.send(&c, &ctx_down()).await.ok();
        Pumble.send(&c, &ctx_up()).await.ok();
        let r = m.reqs();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/wh"));
        assert_eq!(
            r[0].json(),
            json!({"attachments": [{"title": "ruptime Alert", "text": "ruptime Testing", "color": "#5BDD8B"}]})
        );
        assert_eq!(
            r[1].json(),
            json!({"attachments": [{"title": "My Site is down", "text": "connection refused", "color": "#DC3645"}]})
        );
        assert_eq!(r[2].json()["attachments"][0]["title"], "My Site is up");
        assert_eq!(r[2].json()["attachments"][0]["color"], "#5BDD8B");
    }
}
