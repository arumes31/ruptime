//! Notification provider `gotify`. Upstream: server/notification-providers/gotify.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Gotify;

#[async_trait]
impl Notifier for Gotify {
    fn id(&self) -> &'static str {
        "gotify"
    }
    fn name(&self) -> &'static str {
        "Gotify"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("gotifyapplicationToken", "Application Token").required(),
            Field::text("gotifyserverurl", "Server URL").required(),
            Field::number("gotifyPriority", "Priority")
                .required()
                .default_value(8),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let server = cfg_str(config, "gotifyserverurl");
        let server = server.strip_suffix('/').unwrap_or(&server);
        let url = format!(
            "{server}/message?token={}",
            cfg_str(config, "gotifyapplicationToken")
        );
        // `notification.gotifyPriority || 8`
        let priority = match config.get("gotifyPriority") {
            Some(v) if nu::cfg_bool(config, "gotifyPriority") => v.clone(),
            _ => Value::from(8),
        };
        nu::post_json(
            &ctx.http,
            &url,
            &json!({"message": ctx.msg, "priority": priority, "title": "ruptime"}),
        )
        .await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn sends_message() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"gotifyserverurl": format!("{}/", m.url), "gotifyapplicationToken": "tok", "gotifyPriority": 3}),
        );
        for ctx in [test_ctx(), down_ctx()] {
            assert_eq!(
                Gotify.send(&c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].uri.as_str()),
            ("POST", "/message?token=tok")
        );
        assert_eq!(
            r[0].json(),
            json!({"message": "Test message", "priority": 3, "title": "ruptime"})
        );
        assert_eq!(r[1].json()["message"], "[My Site] [🔴 Down] beat msg");
    }

    #[tokio::test]
    async fn default_priority() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"gotifyserverurl": m.url, "gotifyapplicationToken": "tok"}));
        Gotify.send(&c, &test_ctx()).await.ok();
        assert_eq!(m.one().json()["priority"], 8);
    }
}
