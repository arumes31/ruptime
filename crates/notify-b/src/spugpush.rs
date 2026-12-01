//! Notification provider `SpugPush`. Upstream: server/notification-providers/spugpush.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap, Status};
use kuma_plugin::notify_util::{SENT, cfg_str, post_json, status};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::json;

use crate::util::api;

pub struct Spugpush;

#[async_trait]
impl Notifier for Spugpush {
    fn id(&self) -> &'static str {
        "SpugPush"
    }
    fn name(&self) -> &'static str {
        "SpugPush（Spug推送助手）"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("templateKey", "Template Code")
                .required()
                .help("More info on: https://push.spug.cc"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let name = ctx
            .monitor
            .as_ref()
            .map(|m| m.name.as_str())
            .unwrap_or_default();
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
        let (title, content) = match status(ctx) {
            Some(Status::Up) => (
                format!("UptimeKuma 「{name}」 is Up"),
                format!("[✅ Up] {hb_msg}"),
            ),
            Some(Status::Down) => (
                format!("UptimeKuma 「{name}」 is Down"),
                format!("[🔴 Down] {hb_msg}"),
            ),
            _ => ("Uptime Kuma Message".to_string(), ctx.msg.clone()),
        };
        let url = api(&format!(
            "https://push.spug.cc/send/{}",
            cfg_str(config, "templateKey")
        ));
        post_json(
            &ctx.http,
            &url,
            &json!({"title": title, "content": content}),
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
    async fn messages() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"templateKey": "abc"}));
        assert_eq!(
            Spugpush.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        Spugpush.send(&c, &ctx_down()).await.ok();
        Spugpush.send(&c, &ctx_up()).await.ok();
        let r = m.reqs();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/send/abc"));
        assert_eq!(
            r[0].json(),
            json!({"title": "Uptime Kuma Message", "content": "Uptime Kuma Testing"})
        );
        assert_eq!(
            r[1].json(),
            json!({"title": "UptimeKuma 「My Site」 is Down", "content": "[🔴 Down] connection refused"})
        );
        assert_eq!(
            r[2].json(),
            json!({"title": "UptimeKuma 「My Site」 is Up", "content": "[✅ Up] 200 - OK"})
        );
    }
}
