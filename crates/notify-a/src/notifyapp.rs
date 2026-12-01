//! Notification provider `notifyapp`. Upstream: server/notification-providers/notifyapp.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_opt, cfg_str, encode_uri_component as enc};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Notifyapp;

const BASE: &str = "https://push.getnotifyapp.com";

#[async_trait]
impl Notifier for Notifyapp {
    fn id(&self) -> &'static str {
        "notifyapp"
    }
    fn name(&self) -> &'static str {
        "Notify!"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("notifyAppDeviceId", "Device ID or Group ID")
                .required()
                .placeholder("ABC12345"),
            Field::password("notifyAppToken", "Token").required(),
            Field::text("notifyAppIconUrl", "Icon URL"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        send_to(BASE, config, ctx).await
    }
}

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let mut title = ctx
        .monitor
        .as_ref()
        .map(|m| m.name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "ruptime".into());
    if let Some(hb) = &ctx.heartbeat {
        title += if hb.status == Status::Up {
            " is UP"
        } else {
            " is DOWN"
        };
    }
    let mut body = json!({"text": ctx.msg, "title": title});
    if let Some(icon) = cfg_opt(config, "notifyAppIconUrl") {
        body["iconUrl"] = icon.into();
    }
    // Notify! uses this to break through Focus and quiet hours.
    if nu::is_down(ctx) {
        body["timeSensitive"] = true.into();
    }
    let url = format!(
        "{base}/notify-json/{}?token={}",
        enc(&cfg_str(config, "notifyAppDeviceId")),
        enc(&cfg_str(config, "notifyAppToken"))
    );
    nu::post_json(&ctx.http, &url, &body).await?;
    Ok(nu::SENT.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn test_down_up() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"notifyAppDeviceId": "ABC 1", "notifyAppToken": "t&k"}));
        assert_eq!(
            send_to(&m.url, &c, &test_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        send_to(&m.url, &c, &down_ctx()).await.ok();
        send_to(&m.url, &c, &up_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].uri.as_str()),
            ("POST", "/notify-json/ABC%201?token=t%26k")
        );
        assert_eq!(
            r[0].json(),
            json!({"text": "Test message", "title": "ruptime"})
        );
        assert_eq!(
            r[1].json(),
            json!({"text": "[My Site] [🔴 Down] beat msg", "title": "My Site is DOWN", "timeSensitive": true})
        );
        assert_eq!(
            r[2].json(),
            json!({"text": "[My Site] [✅ Up] beat msg", "title": "My Site is UP"})
        );
    }
}
