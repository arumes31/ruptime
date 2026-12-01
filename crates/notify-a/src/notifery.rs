//! Notification provider `notifery`. Upstream: server/notification-providers/notifery.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Notifery;

const BASE: &str = "https://api.notifery.com";

#[async_trait]
impl Notifier for Notifery {
    fn id(&self) -> &'static str {
        "notifery"
    }
    fn name(&self) -> &'static str {
        "Notifery"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("notiferyApiKey", "API Key").required(),
            Field::text("notiferyTitle", "Title").placeholder("ruptime Alert"),
            Field::text("notiferyGroup", "Group").placeholder("Optional"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        send_to(BASE, config, ctx).await
    }
}

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let mut message = ctx.msg.clone();
    if let (Some(base_url), Some(m)) = (
        ctx.base_url.as_deref().filter(|b| !b.is_empty()),
        &ctx.monitor,
    ) {
        message += &format!("\n\nMonitor: {base_url}/dashboard/{}", m.id);
    }
    let mut data = json!({
        "title": cfg_opt(config, "notiferyTitle").unwrap_or_else(|| "ruptime Alert".into()),
        "message": message,
    });
    if let Some(group) = cfg_opt(config, "notiferyGroup") {
        data["group"] = group.into();
    }
    if let Some(hb) = &ctx.heartbeat {
        data["code"] = if hb.status == Status::Up { 0 } else { 1 }.into();
        if let Some(ping) = hb.ping.filter(|p| *p != 0.0) {
            data["duration"] = ping.into();
        }
    }
    let req = ctx
        .http
        .post(format!("{base}/event"))
        .header("x-api-key", cfg_str(config, "notiferyApiKey"))
        .json(&data);
    nu::send(req).await?;
    Ok(nu::SENT.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn test_and_down() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"notiferyApiKey": "key", "notiferyGroup": "ops"}));
        assert_eq!(
            send_to(&m.url, &c, &test_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        let ctx = NotifyContext {
            base_url: Some("https://ruptime.test".into()),
            ..down_ctx()
        };
        send_to(&m.url, &c, &ctx).await.ok();
        let r = m.requests();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/event"));
        assert_eq!(r[0].header("x-api-key"), "key");
        assert_eq!(
            r[0].json(),
            json!({"title": "ruptime Alert", "message": "Test message", "group": "ops"})
        );
        assert_eq!(
            r[1].json(),
            json!({"title": "ruptime Alert", "message": "[My Site] [🔴 Down] beat msg\n\nMonitor: https://ruptime.test/dashboard/1",
                "group": "ops", "code": 1, "duration": 42.0})
        );
    }
}
