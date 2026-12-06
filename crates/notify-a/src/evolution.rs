//! Notification provider `evolution`. Upstream: server/notification-providers/evolution.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_bool, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

use ruptime_plugin::notify_util::encode_uri_component;

pub struct Evolution;

#[async_trait]
impl Notifier for Evolution {
    fn id(&self) -> &'static str {
        "evolution"
    }
    fn name(&self) -> &'static str {
        "WhatsApp (Evolution)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("evolutionInstanceName", "Instance Name").required(),
            Field::text("evolutionApiUrl", "API URL").placeholder("https://evoapicloud.com/"),
            Field::password("evolutionAuthToken", "Token").required(),
            Field::text("evolutionRecipient", "Phone Number / Contact ID / Group ID").required(),
            Field::bool("evolutionUseCustomMessage", "Custom Message (optional)")
                .help("Leave empty to use the default message."),
            Field::textarea("evolutionCustomMessage", "Custom Message")
                .required()
                .show_when("evolutionUseCustomMessage", &["true"]),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let custom = cfg_str(config, "evolutionCustomMessage");
        let text = if cfg_bool(config, "evolutionUseCustomMessage") && !custom.trim().is_empty() {
            nu::render_template(&custom, ctx)?
        } else {
            ctx.msg.clone()
        };
        // upstream default host (sic)
        let base = cfg_opt(config, "evolutionApiUrl")
            .unwrap_or_else(|| "https://evolapicloud.com/".into());
        let url = format!(
            "{}/message/sendText/{}",
            base.trim_end_matches('/'),
            encode_uri_component(&cfg_str(config, "evolutionInstanceName"))
        );
        let req = ctx
            .http
            .post(url)
            .header("Accept", "application/json")
            .header("apikey", cfg_str(config, "evolutionAuthToken"))
            .json(&json!({"number": cfg_str(config, "evolutionRecipient"), "text": text}));
        nu::send(req).await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn sends_default_and_custom() {
        let m = mock(200, "{}").await;
        let mut c = cfg(
            json!({"evolutionApiUrl": format!("{}//", m.url), "evolutionInstanceName": "my inst",
            "evolutionAuthToken": "t", "evolutionRecipient": "123"}),
        );
        assert_eq!(
            Evolution.send(&c, &test_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        c.insert("evolutionUseCustomMessage".into(), true.into());
        c.insert(
            "evolutionCustomMessage".into(),
            "{{name}} is {{status}}".into(),
        );
        Evolution.send(&c, &down_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/message/sendText/my%20inst")
        );
        assert_eq!(r[0].header("apikey"), "t");
        assert_eq!(r[0].header("content-type"), "application/json");
        assert_eq!(
            r[0].json(),
            json!({"number": "123", "text": "Test message"})
        );
        assert_eq!(r[1].json()["text"], "My Site is 🔴 Down");
    }
}
