//! Notification provider `FreeMobile`. Upstream: server/notification-providers/freemobile.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str, encode_uri_component};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

const BASE: &str = "https://smsapi.free-mobile.fr";

pub struct Freemobile;

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let url = format!(
        "{base}/sendmsg?msg={}",
        encode_uri_component(&ctx.msg.replacen('🔴', "⛔️", 1))
    );
    let body = json!({"user": cfg_str(config, "freemobileUser"), "pass": cfg_str(config, "freemobilePass")});
    nu::post_json(&ctx.http, &url, &body).await?;
    Ok(nu::SENT.into())
}

#[async_trait]
impl Notifier for Freemobile {
    fn id(&self) -> &'static str {
        "FreeMobile"
    }
    fn name(&self) -> &'static str {
        "FreeMobile (mobile.free.fr)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("freemobileUser", "Free Mobile User Identifier").required(),
            Field::text("freemobilePass", "Free Mobile API Key").required(),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        send_to(BASE, config, ctx).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn sends() {
        let m = mock(200, "").await;
        let c = cfg(json!({"freemobileUser": "u", "freemobilePass": "p"}));
        assert_eq!(
            send_to(&m.url, &c, &test_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        send_to(&m.url, &c, &down_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].uri.as_str()),
            ("POST", "/sendmsg?msg=Test%20message")
        );
        assert_eq!(r[0].json(), json!({"user": "u", "pass": "p"}));
        assert_eq!(
            r[1].query(),
            vec![(
                "msg".to_string(),
                "[My Site] [⛔️ Down] beat msg".to_string()
            )]
        );
    }
}
