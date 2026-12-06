//! Notification provider `VKTeams`. Upstream: server/notification-providers/vkteams.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{
    SENT, cfg_bool, cfg_opt, cfg_str, json_body, render_template, send,
};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::Value;

use crate::util::api;

pub struct Vkteams;

#[async_trait]
impl Notifier for Vkteams {
    fn id(&self) -> &'static str {
        "VKTeams"
    }
    fn name(&self) -> &'static str {
        "VKTeams"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("vkteamsBotToken", "Bot Token").required(),
            Field::text("vkteamsChatId", "Chat ID").required().placeholder("*****@chat.agent").help(
                "For users, this is their email address. For groups and channels, get the ID from their settings and append @chat.agent",
            ),
            Field::text("vkteamsBaseUrl", "API URL")
                .required()
                .default_value("https://myteam.mail.ru")
                .help("VKTeams base API URL, may differ in On-Premise solution. Default: https://myteam.mail.ru"),
            Field::bool("vkteamsUseTemplate", "Use custom message template")
                .help("If enabled, the message will be sent using a custom template."),
            Field::select(
                "vkteamsTemplateFormat",
                "Message Format",
                &[("plain", "Plain Text"), ("MarkdownV2", "MarkdownV2"), ("HTML", "HTML")],
            )
            .required()
            .default_value("plain")
            .help("For message styling, VKTeams supports plain text, MarkdownV2, and HTML formatting.")
            .show_when("vkteamsUseTemplate", &["true"]),
            Field::textarea("vkteamsTemplate", "Message Template")
                .required()
                .show_when("vkteamsUseTemplate", &["true"]),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let base =
            cfg_opt(config, "vkteamsBaseUrl").unwrap_or_else(|| api("https://myteam.mail.ru"));
        let base = base.strip_suffix('/').unwrap_or(&base);
        let mut params = vec![
            ("token", cfg_str(config, "vkteamsBotToken")),
            ("chatId", cfg_str(config, "vkteamsChatId")),
            ("text", ctx.msg.clone()),
        ];
        if cfg_bool(config, "vkteamsUseTemplate")
            && let Some(tpl) = cfg_opt(config, "vkteamsTemplate")
        {
            params[2].1 = render_template(&tpl, ctx)?;
            if let Some(fmt) = cfg_opt(config, "vkteamsTemplateFormat").filter(|f| f != "plain") {
                params.push(("parseMode", fmt));
            }
        }
        let resp = send(
            ctx.http
                .get(format!("{base}/bot/v1/messages/sendText"))
                .query(&params),
        )
        .await?;
        let data = json_body(resp).await?;
        if data.get("ok") == Some(&Value::Bool(false)) {
            let desc = match data.get("description") {
                Some(Value::String(s)) => s.clone(),
                Some(v) => v.to_string(),
                None => "undefined".into(),
            };
            anyhow::bail!("VKTeams API returned error: {desc}");
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use serde_json::json;

    #[tokio::test]
    async fn plain_message() {
        let m = mock(200, r#"{"ok": true}"#).await;
        let c = cfg(
            json!({"vkteamsBotToken": "t", "vkteamsChatId": "a@b", "vkteamsBaseUrl": format!("{}/", m.url)}),
        );
        assert_eq!(
            Vkteams.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!(
            (r.method.as_str(), r.path()),
            ("GET", "/bot/v1/messages/sendText")
        );
        assert_eq!(
            r.query(),
            vec![
                ("token".into(), "t".into()),
                ("chatId".into(), "a@b".into()),
                ("text".into(), "ruptime Testing".into())
            ]
        );
    }

    #[tokio::test]
    async fn template_with_parse_mode_default_url() {
        let m = mock(200, r#"{"ok": true}"#).await;
        let c = cfg(
            json!({"vkteamsBotToken": "t", "vkteamsChatId": "a@b", "vkteamsUseTemplate": true,
            "vkteamsTemplate": "*{{ name }}*", "vkteamsTemplateFormat": "MarkdownV2"}),
        );
        Vkteams.send(&c, &ctx_down()).await.ok();
        let q = m.one().query();
        assert_eq!(q[2], ("text".into(), "*My Site*".into()));
        assert_eq!(q[3], ("parseMode".into(), "MarkdownV2".into()));
    }

    #[tokio::test]
    async fn api_error() {
        let m = mock(200, r#"{"ok": false, "description": "Invalid token"}"#).await;
        let c = cfg(json!({"vkteamsBaseUrl": m.url}));
        let e = Vkteams
            .send(&c, &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some("VKTeams API returned error: Invalid token")
        );
    }
}
