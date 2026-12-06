//! Notification provider `HomeAssistant`. Upstream: server/notification-providers/home-assistant.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct HomeAssistant;

#[async_trait]
impl Notifier for HomeAssistant {
    fn id(&self) -> &'static str {
        "HomeAssistant"
    }
    fn name(&self) -> &'static str {
        "Home Assistant"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::url("homeAssistantUrl", "Home Assistant URL").required(),
            Field::text("longLivedAccessToken", "Long-Lived Access Token").required(),
            Field::text("notificationService", "Notification Action")
                .placeholder("default: notify all devices"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let service = cfg_opt(config, "notificationService").unwrap_or_else(|| "notify".into());
        let ha = cfg_str(config, "homeAssistantUrl");
        let url = format!(
            "{}/api/services/notify/{service}",
            ha.trim().trim_end_matches('/')
        );
        let mut body = json!({"title": "ruptime", "message": ctx.msg});
        if service != "persistent_notification" {
            // undefined name/status are dropped by JSON.stringify
            let mut data = JsonMap::new();
            if let Some(m) = &ctx.monitor {
                data.insert("name".into(), m.name.clone().into());
            }
            if let Some(s) = nu::status(ctx) {
                data.insert("status".into(), i16::from(s).into());
            }
            data.insert("channel".into(), "ruptime".into());
            if let Some(icon) = nu::icon_url(ctx) {
                data.insert("icon_url".into(), icon.into());
            }
            body["data"] = data.into();
        }
        let req = ctx
            .http
            .post(url)
            .header(
                "Authorization",
                format!("Bearer {}", cfg_str(config, "longLivedAccessToken")),
            )
            .json(&body);
        nu::send(req).await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn test_and_down() {
        let m = mock(200, "[]").await;
        let c = cfg(
            json!({"homeAssistantUrl": format!(" {}// ", m.url), "longLivedAccessToken": "tok"}),
        );
        for ctx in [test_ctx(), down_ctx()] {
            assert_eq!(
                HomeAssistant.send(&c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/api/services/notify/notify")
        );
        assert_eq!(r[0].header("authorization"), "Bearer tok");
        assert_eq!(
            r[0].json(),
            json!({"title": "ruptime", "message": "Test message", "data": {"channel": "ruptime"}})
        );
        assert_eq!(r[1].json()["data"]["name"], "My Site");
        assert_eq!(r[1].json()["data"]["status"], 0);
    }

    #[tokio::test]
    async fn persistent_notification_has_no_data() {
        let m = mock(200, "[]").await;
        let c = cfg(
            json!({"homeAssistantUrl": m.url, "notificationService": "persistent_notification"}),
        );
        HomeAssistant.send(&c, &up_ctx()).await.ok();
        let r = m.one();
        assert_eq!(r.path(), "/api/services/notify/persistent_notification");
        assert_eq!(
            r.json(),
            json!({"title": "ruptime", "message": "[My Site] [✅ Up] beat msg"})
        );
    }
}
