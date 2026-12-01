//! Notification provider `pushy`. Upstream: server/notification-providers/pushy.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_str, post_json};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

use crate::util::api;

pub struct Pushy;

#[async_trait]
impl Notifier for Pushy {
    fn id(&self) -> &'static str {
        "pushy"
    }
    fn name(&self) -> &'static str {
        "Pushy"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("pushyAPIKey", "Secret API Key").required(),
            Field::password("pushyToken", "Device token").required(),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let url = api(&format!(
            "https://api.pushy.me/push?api_key={}",
            cfg_str(config, "pushyAPIKey")
        ));
        let body = json!({
            "to": config.get("pushyToken"),
            "data": {"message": "ruptime"},
            "notification": {"body": ctx.msg, "badge": 1, "sound": "ping.aiff"},
        });
        post_json(&ctx.http, &url, &body).await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn test_message() {
        let m = mock(200, r#"{"success":true}"#).await;
        let c = cfg(json!({"pushyAPIKey": "k", "pushyToken": "dev"}));
        assert_eq!(
            Pushy.send(&c, &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/push"));
        assert_eq!(r.query(), vec![("api_key".to_string(), "k".to_string())]);
        assert_eq!(
            r.json(),
            json!({"to": "dev", "data": {"message": "ruptime"},
                "notification": {"body": "[My Site] [🔴 Down] connection refused", "badge": 1, "sound": "ping.aiff"}})
        );
    }
}
