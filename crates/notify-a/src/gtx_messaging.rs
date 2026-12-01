//! Notification provider `gtxmessaging`. Upstream: server/notification-providers/gtx-messaging.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};

const BASE: &str = "https://rest.gtx-messaging.net";

pub struct GtxMessaging;

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    // The UP/DOWN symbols would be replaced with `???` by gtx-messaging
    let text = ctx.msg.replace("🔴 ", "").replace("✅ ", "");
    let form = [
        (
            "from",
            cfg_str(config, "gtxMessagingFrom").trim().to_string(),
        ),
        ("to", cfg_str(config, "gtxMessagingTo").trim().to_string()),
        ("text", text),
    ];
    let url = format!(
        "{base}/smsc/sendsms/{}/json",
        cfg_str(config, "gtxMessagingApiKey")
    );
    nu::send(ctx.http.post(url).form(&form)).await?;
    Ok(nu::SENT.into())
}

#[async_trait]
impl Notifier for GtxMessaging {
    fn id(&self) -> &'static str {
        "gtxmessaging"
    }
    fn name(&self) -> &'static str {
        "GtxMessaging"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("gtxMessagingApiKey", "API Key").required(),
            Field::text(
                "gtxMessagingFrom",
                "From Phone Number / Transmission Path Originating Address (TPOA)",
            )
            .required(),
            Field::text("gtxMessagingTo", "To Phone Number").required(),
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
    use serde_json::json;

    #[tokio::test]
    async fn sends_form() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"gtxMessagingApiKey": "key", "gtxMessagingFrom": " ruptime ", "gtxMessagingTo": "+4912 "}),
        );
        for ctx in [test_ctx(), down_ctx()] {
            assert_eq!(
                send_to(&m.url, &c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/smsc/sendsms/key/json")
        );
        assert_eq!(
            r[0].header("content-type"),
            "application/x-www-form-urlencoded"
        );
        let f = |s: &str| s.to_string();
        assert_eq!(
            r[1].form(),
            vec![
                ("from".into(), f("ruptime")),
                ("to".into(), f("+4912")),
                ("text".into(), f("[My Site] [Down] beat msg"))
            ]
        );
    }
}
