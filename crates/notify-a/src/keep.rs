//! Notification provider `Keep`. Upstream: server/notification-providers/keep.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Keep;

#[async_trait]
impl Notifier for Keep {
    fn id(&self) -> &'static str {
        "Keep"
    }
    fn name(&self) -> &'static str {
        "Keep"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::url("webhookURL", "Host URL")
                .required()
                .default_value(""),
            Field::password("webhookAPIKey", "API Key").required(),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let data = json!({"heartbeat": nu::ctx_heartbeat_json(ctx), "monitor": nu::ctx_monitor_json(ctx), "msg": ctx.msg});
        let url = cfg_str(config, "webhookURL");
        let url = format!(
            "{}/alerts/event/uptimekuma",
            url.strip_suffix('/').unwrap_or(&url)
        );
        nu::send(
            ctx.http
                .post(url)
                .header("x-api-key", cfg_str(config, "webhookAPIKey"))
                .json(&data),
        )
        .await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;
    use serde_json::Value;

    #[tokio::test]
    async fn test_and_down() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"webhookURL": format!("{}/", m.url), "webhookAPIKey": "k"}));
        for ctx in [test_ctx(), down_ctx()] {
            assert_eq!(
                Keep.send(&c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/alerts/event/uptimekuma")
        );
        assert_eq!(r[0].header("x-api-key"), "k");
        assert_eq!(r[0].header("content-type"), "application/json");
        assert_eq!(
            r[0].json(),
            json!({"heartbeat": Value::Null, "monitor": Value::Null, "msg": "Test message"})
        );
        assert_eq!(r[1].json()["monitor"]["name"], "My Site");
        assert_eq!(r[1].json()["heartbeat"]["status"], 0);
    }
}
