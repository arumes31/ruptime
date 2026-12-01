//! Notification provider `GrafanaOncall`. Upstream: server/notification-providers/grafana-oncall.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_opt};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct GrafanaOncall;

#[async_trait]
impl Notifier for GrafanaOncall {
    fn id(&self) -> &'static str {
        "GrafanaOncall"
    }
    fn name(&self) -> &'static str {
        "Grafana Oncall"
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::text("GrafanaOncallURL", "Grafana Oncall URL").required()]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let url = cfg_opt(config, "GrafanaOncallURL")
            .ok_or_else(|| anyhow::anyhow!("GrafanaOncallURL cannot be empty"))?;
        let name = ctx
            .monitor
            .as_ref()
            .map(|m| m.name.clone())
            .unwrap_or_default();
        let body = match &ctx.heartbeat {
            None => {
                json!({"title": "General notification", "message": ctx.msg, "state": "alerting"})
            }
            Some(h) if h.status == Status::Down => {
                json!({"title": format!("{name} is down"), "message": nu::heartbeat_json(h, ctx)["msg"], "state": "alerting"})
            }
            Some(h) if h.status == Status::Up => {
                json!({"title": format!("{name} is up"), "message": nu::heartbeat_json(h, ctx)["msg"], "state": "ok"})
            }
            // upstream returns undefined (no request) for other statuses
            Some(_) => return Ok(String::new()),
        };
        nu::post_json(&ctx.http, &url, &body).await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn test_down_up() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"GrafanaOncallURL": format!("{}/hook", m.url)}));
        for ctx in [test_ctx(), down_ctx(), up_ctx()] {
            assert_eq!(
                GrafanaOncall.send(&c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/hook"));
        assert_eq!(
            r[0].json(),
            json!({"title": "General notification", "message": "Test message", "state": "alerting"})
        );
        assert_eq!(
            r[1].json(),
            json!({"title": "My Site is down", "message": "beat msg", "state": "alerting"})
        );
        assert_eq!(
            r[2].json(),
            json!({"title": "My Site is up", "message": "beat msg", "state": "ok"})
        );
    }

    #[tokio::test]
    async fn empty_url() {
        let e = GrafanaOncall
            .send(&cfg(json!({})), &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("GrafanaOncallURL cannot be empty"));
    }
}
