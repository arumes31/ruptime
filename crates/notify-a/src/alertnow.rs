//! Notification provider `AlertNow`. Upstream: server/notification-providers/alertnow.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::notify_util::{self as nu, cfg_str};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Alertnow;

#[async_trait]
impl Notifier for Alertnow {
    fn id(&self) -> &'static str {
        "AlertNow"
    }
    fn name(&self) -> &'static str {
        "AlertNow"
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::text("alertNowWebhookURL", "Webhook URL").required()]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        // Upstream reads `heartbeatJSON.name`, which heartbeats don't have (and crashes on UP); the monitor name is meant.
        let name = ctx
            .monitor
            .as_ref()
            .map(|m| m.name.clone())
            .unwrap_or_default();
        let mut text = String::new();
        let mut status = "open";
        let mut event_type = "ERROR";
        let mut event_id = chrono::Utc::now().format("%Y%m%d").to_string();
        if nu::is_up(ctx) {
            text = format!("[{name}] ✅ Application is back online");
            status = "close";
            event_type = "INFO";
        } else if nu::is_down(ctx) {
            text = format!("[{name}] 🔴 Application went down");
        }
        text.push_str(&format!(" - {}", ctx.msg));
        if let (Some(base), Some(m)) = (
            ctx.base_url.as_deref().filter(|b| !b.is_empty()),
            &ctx.monitor,
        ) {
            text.push_str(&format!(" >> {base}/dashboard/{}", m.id));
        }
        // Upstream opens with "<date>" and closes with "<date>_<name>", so the close never matches the open;
        // use one stable per-monitor id for both (test sends keep the date id).
        if let Some(m) = ctx.monitor.as_ref().filter(|_| ctx.heartbeat.is_some()) {
            event_id = format!("uptime-kuma-{}", m.id);
        }
        let body = json!({"summary": text, "status": status, "event_type": event_type, "event_id": event_id});
        nu::post_json(&ctx.http, &cfg_str(config, "alertNowWebhookURL"), &body).await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn sends_events() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"alertNowWebhookURL": format!("{}/hook", m.url)}));
        let mut up = up_ctx();
        up.base_url = Some("https://kuma.test".into());
        for ctx in [test_ctx(), down_ctx(), up] {
            assert_eq!(
                Alertnow.send(&c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/hook"));
        let day = chrono::Utc::now().format("%Y%m%d").to_string();
        assert_eq!(
            r[0].json(),
            json!({"summary": " - Test message", "status": "open", "event_type": "ERROR", "event_id": day})
        );
        assert_eq!(
            r[1].json()["summary"],
            "[My Site] 🔴 Application went down - [My Site] [🔴 Down] beat msg"
        );
        assert_eq!(r[1].json()["event_id"], "uptime-kuma-1");
        assert_eq!(
            r[2].json(),
            json!({"summary": "[My Site] ✅ Application is back online - [My Site] [✅ Up] beat msg >> https://kuma.test/dashboard/1",
                "status": "close", "event_type": "INFO", "event_id": "uptime-kuma-1"})
        );
    }
}
