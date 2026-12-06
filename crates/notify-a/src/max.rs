//! Notification provider `max`. Upstream: server/notification-providers/max.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_bool, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Max;

#[async_trait]
impl Notifier for Max {
    fn id(&self) -> &'static str {
        "max"
    }
    fn name(&self) -> &'static str {
        "MAX messenger"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("maxBotToken", "Bot Token").required().help(
                "You can get a MAX bot token and other details from https://dev.max.ru/docs.",
            ),
            Field::text("maxApiUrl", "API URL")
                .required()
                .default_value("https://platform-api.max.ru")
                .help("Base API URL for MAX messenger. Default: https://platform-api.max.ru"),
            Field::text("maxChatID", "Chat ID")
                .required()
                .help("Specify the chat identifier in MAX where messages should be delivered."),
            Field::bool("maxUseTemplate", "Use custom message template")
                .help("If enabled, the message will be sent using a custom template."),
            Field::select(
                "maxTemplateFormat",
                "Message Format",
                &[
                    ("plain", "Plain Text"),
                    ("markdown", "Markdown"),
                    ("html", "HTML"),
                ],
            )
            .required()
            .default_value("plain")
            .help("MAX messenger supports plain text, Markdown and HTML formatting.")
            .show_when("maxUseTemplate", &["true"]),
            Field::textarea("maxTemplate", "Message Template")
                .required()
                .show_when("maxUseTemplate", &["true"]),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let base =
            cfg_opt(config, "maxApiUrl").unwrap_or_else(|| "https://platform-api.max.ru".into());
        let base = base.strip_suffix('/').unwrap_or(&base);
        let mut body = json!({"text": ctx.msg});
        if let Some(tpl) =
            cfg_opt(config, "maxTemplate").filter(|_| cfg_bool(config, "maxUseTemplate"))
        {
            body["text"] = nu::render_template(&tpl, ctx)?.into();
            if let Some(fmt) = cfg_opt(config, "maxTemplateFormat").filter(|f| f != "plain") {
                body["format"] = fmt.into();
            }
        }
        let req = ctx
            .http
            .post(format!("{base}/messages"))
            .query(&[("chat_id", cfg_str(config, "maxChatID"))])
            .header("Authorization", cfg_str(config, "maxBotToken"))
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
    async fn plain_and_template() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"maxBotToken": "tok", "maxApiUrl": format!("{}/", m.url), "maxChatID": "-123"}),
        );
        assert_eq!(
            Max.send(&c, &test_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        let mut t = c.clone();
        t.extend(cfg(json!({"maxUseTemplate": true, "maxTemplate": "{{status}} {{name}}", "maxTemplateFormat": "markdown"})));
        Max.send(&t, &down_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].uri.as_str()),
            ("POST", "/messages?chat_id=-123")
        );
        assert_eq!(r[0].header("authorization"), "tok");
        assert_eq!(r[0].json(), json!({"text": "Test message"}));
        assert_eq!(
            r[1].json(),
            json!({"text": "🔴 Down My Site", "format": "markdown"})
        );
    }
}
