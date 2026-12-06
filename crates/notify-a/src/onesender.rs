//! Notification provider `Onesender`. Upstream: server/notification-providers/onesender.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Onesender;

#[async_trait]
impl Notifier for Onesender {
    fn id(&self) -> &'static str {
        "Onesender"
    }
    fn name(&self) -> &'static str {
        "Onesender"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::url("onesenderURL", "Host Onesender").required().placeholder("https://xxxxxxxxxxx.com/api/v1/messages"),
            Field::password("onesenderToken", "Token Onesender")
                .required()
                .help("You can get the URL and Token by going to the Onesender website. More info https://onesender.net/"),
            Field::select("onesenderTypeReceiver", "Recipient Type", &[("private", "Private Number"), ("group", "Group ID")]).required(),
            Field::text("onesenderReceiver", "Recipient")
                .required()
                .placeholder("628123456789 or 628123456789-34534")
                .help("Private: a valid phone number, ex: 628123456789. Group: a valid GroupID, ex: 628123456789-342345"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let receiver = cfg_str(config, "onesenderReceiver");
        let (to, recipient_type) = if cfg_str(config, "onesenderTypeReceiver") == "private" {
            (format!("{receiver}@s.whatsapp.net"), "individual")
        } else {
            (format!("{receiver}@g.us"), "group")
        };
        let data = json!({
            "heartbeat": nu::ctx_heartbeat_json(ctx),
            "monitor": nu::ctx_monitor_json(ctx),
            "msg": ctx.msg,
            "to": to,
            "type": "text",
            "recipient_type": recipient_type,
            "text": {"body": ctx.msg},
        });
        let req = ctx
            .http
            .post(cfg_str(config, "onesenderURL"))
            .header(
                "Authorization",
                format!("Bearer {}", cfg_str(config, "onesenderToken")),
            )
            .json(&data);
        nu::send(req).await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn private_and_group() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"onesenderURL": format!("{}/api/v1/messages", m.url), "onesenderToken": "t",
            "onesenderTypeReceiver": "private", "onesenderReceiver": "628123"}),
        );
        assert_eq!(
            Onesender.send(&c, &test_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        let mut g = c.clone();
        g.insert("onesenderTypeReceiver".into(), "group".into());
        Onesender.send(&g, &down_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/api/v1/messages")
        );
        assert_eq!(r[0].header("authorization"), "Bearer t");
        assert_eq!(
            r[0].json(),
            json!({"heartbeat": null, "monitor": null, "msg": "Test message", "to": "628123@s.whatsapp.net", "type": "text",
                "recipient_type": "individual", "text": {"body": "Test message"}})
        );
        let b = r[1].json();
        assert_eq!(
            (b["to"].as_str(), b["recipient_type"].as_str()),
            (Some("628123@g.us"), Some("group"))
        );
        assert_eq!(b["heartbeat"]["status"], 0);
        assert_eq!(b["monitor"]["name"], "My Site");
    }
}
