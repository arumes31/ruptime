//! Notification provider `Bitrix24`. Upstream: server/notification-providers/bitrix24.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};

pub struct Bitrix24;

#[async_trait]
impl Notifier for Bitrix24 {
    fn id(&self) -> &'static str {
        "Bitrix24"
    }
    fn name(&self) -> &'static str {
        "Bitrix24"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("bitrix24WebhookURL", "Bitrix24 Webhook URL").required(),
            Field::text("bitrix24UserID", "User ID")
                .required()
                .help("Enter your user ID in Bitrix24. You can find out the ID from the link by going to the user's profile."),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        // Colors as upstream (UP gets the red one).
        let color = if nu::is_up(ctx) { "#b73419" } else { "#67b518" };
        let params = [
            ("user_id", cfg_str(config, "bitrix24UserID")),
            ("message", "[B]ruptime[/B]".into()),
            ("ATTACH[COLOR]", color.into()),
            ("ATTACH[BLOCKS][0][MESSAGE]", ctx.msg.clone()),
        ];
        let url = format!(
            "{}/im.notify.system.add.json",
            cfg_str(config, "bitrix24WebhookURL")
        );
        nu::send(ctx.http.get(url).query(&params)).await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;
    use serde_json::json;

    #[tokio::test]
    async fn sends_get() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"bitrix24WebhookURL": format!("{}/rest/1/abc", m.url), "bitrix24UserID": "7"}),
        );
        for ctx in [test_ctx(), up_ctx()] {
            assert_eq!(
                Bitrix24.send(&c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("GET", "/rest/1/abc/im.notify.system.add.json")
        );
        let q = |color: &str, msg: &str| -> Vec<(String, String)> {
            [
                ("user_id", "7"),
                ("message", "[B]ruptime[/B]"),
                ("ATTACH[COLOR]", color),
                ("ATTACH[BLOCKS][0][MESSAGE]", msg),
            ]
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
        };
        assert_eq!(r[0].query(), q("#67b518", "Test message"));
        assert_eq!(r[1].query(), q("#b73419", "[My Site] [✅ Up] beat msg"));
    }
}
