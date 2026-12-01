//! Notification provider `pushbullet`. Upstream: server/notification-providers/pushbullet.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap, Status};
use kuma_plugin::notify_util::{SENT, cfg_str, send, status};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::json;

use crate::util::{api, local_time};

pub struct Pushbullet;

#[async_trait]
impl Notifier for Pushbullet {
    fn id(&self) -> &'static str {
        "pushbullet"
    }
    fn name(&self) -> &'static str {
        "Pushbullet"
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::password("pushbulletAccessToken", "Access Token").required()]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let name = ctx
            .monitor
            .as_ref()
            .map(|m| m.name.as_str())
            .unwrap_or("undefined");
        let hb_msg = ctx
            .heartbeat
            .as_ref()
            .map(|h| {
                if h.msg.is_empty() {
                    "N/A"
                } else {
                    h.msg.as_str()
                }
            })
            .unwrap_or_default();
        let (tz, local) = local_time(ctx).unwrap_or_default();
        let data = match status(ctx) {
            None => json!({"type": "note", "title": "Uptime Kuma Alert", "body": ctx.msg}),
            Some(s @ (Status::Down | Status::Up)) => {
                let tag = if s == Status::Down {
                    "[🔴 Down] "
                } else {
                    "[✅ Up] "
                };
                json!({"type": "note", "title": format!("UptimeKuma Alert: {name}"),
                    "body": format!("{tag}{hb_msg}\nTime ({tz}): {local}")})
            }
            // upstream sends nothing for other statuses but still reports success
            Some(_) => return Ok(SENT.into()),
        };
        send(
            ctx.http
                .post(api("https://api.pushbullet.com/v2/pushes"))
                .header("Access-Token", cfg_str(config, "pushbulletAccessToken"))
                .json(&data),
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
        let m = mock(200, "{}").await;
        let c = cfg(json!({"pushbulletAccessToken": "tok"}));
        assert_eq!(
            Pushbullet.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        Pushbullet.send(&c, &ctx_down()).await.ok();
        Pushbullet.send(&c, &ctx_up()).await.ok();
        let r = m.reqs();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/v2/pushes"));
        assert_eq!(r[0].header("access-token"), "tok");
        assert_eq!(
            r[0].json(),
            json!({"type": "note", "title": "Uptime Kuma Alert", "body": "Uptime Kuma Testing"})
        );
        assert_eq!(
            r[1].json(),
            json!({"type": "note", "title": "UptimeKuma Alert: My Site",
                "body": "[🔴 Down] connection refused\nTime (UTC): 2026-01-02 03:04:05"})
        );
        assert_eq!(
            r[2].json()["body"],
            "[✅ Up] 200 - OK\nTime (UTC): 2026-01-02 03:04:05"
        );
    }
}
