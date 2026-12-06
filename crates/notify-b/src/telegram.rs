//! Notification provider `telegram`. Upstream: server/notification-providers/telegram.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{
    SENT, cfg_bool, cfg_str, cfg_template, ctx_heartbeat_json, ctx_monitor_json, post_json,
    render_template, render_template_json,
};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Telegram;

/// Upstream `escapeMarkdownV2`, plus the backtick Telegram also requires (upstream misses it).
fn escape_md(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "_*[]()~>#+-=|{}.!\\`".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Upstream `escapeObjectRecursive` for JSON values.
fn escape_value(v: &Value) -> Value {
    match v {
        Value::String(s) => Value::String(escape_md(s)),
        Value::Array(a) => Value::Array(a.iter().map(escape_value).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, v)| (k.clone(), escape_value(v)))
                .collect(),
        ),
        v => v.clone(),
    }
}

/// Upstream MarkdownV2 path: escape `msg`, `monitorJSON` and `heartbeatJSON` recursively, then render.
/// Test sends render against escaped placeholder values, like upstream.
fn render_markdown_v2(template: &str, ctx: &NotifyContext) -> anyhow::Result<String> {
    let monitor = match ctx_monitor_json(ctx) {
        Value::Null => json!({
            "name": escape_md("Monitor Name not available"),
            "hostname": escape_md("testing.hostname"),
            "url": escape_md("testing.hostname"),
        }),
        m => escape_value(&m),
    };
    render_template_json(
        template,
        &escape_md(&ctx.msg),
        monitor,
        escape_value(&ctx_heartbeat_json(ctx)),
    )
}

#[async_trait]
impl Notifier for Telegram {
    fn id(&self) -> &'static str {
        "telegram"
    }
    fn name(&self) -> &'static str {
        "Telegram"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("telegramBotToken", "Bot Token").required().help("You can get a token from https://t.me/BotFather."),
            Field::text("telegramChatID", "Chat ID").required().help(
                "Support Direct Chat / Group / Channel's Chat ID. You can get your chat ID by sending a message to the bot and going to this URL to view the chat_id: <server url>/bot<YOUR BOT TOKEN HERE>/getUpdates",
            ),
            Field::text("telegramMessageThreadID", "(Optional) Message Thread ID").help(
                "Optional Unique identifier for the target message thread (topic) of the forum; for forum supergroups only",
            ),
            Field::text("telegramServerUrl", "(Optional) Server Url").default_value("https://api.telegram.org").help(
                "To lift Telegram's bot api limitations or gain access in blocked areas (China, Iran, etc). For more information click https://core.telegram.org/bots/api#using-a-local-bot-api-server. Default: https://api.telegram.org",
            ),
            Field::bool("telegramUseTemplate", "Use custom message template")
                .help("If enabled, the message will be sent using a custom template."),
            Field::select("telegramTemplateParseMode", "Message Format", &[("plain", "Plain Text"), ("HTML", "HTML"), ("MarkdownV2", "MarkdownV2")])
                .required()
                .help("Telegram allows using different markup languages for messages, see Telegram https://core.telegram.org/bots/api#formatting-options for specifc details.")
                .show_when("telegramUseTemplate", &["true"]),
            Field::textarea("telegramTemplate", "Message Template")
                .required()
                .show_when("telegramUseTemplate", &["true"])
                .placeholder("ruptime Alert{% if monitorJSON %} - {{ monitorJSON['name'] }}{% endif %}\n{{ msg }}"),
            Field::bool("telegramSendSilently", "Send Silently")
                .help("Sends the message silently. Users will receive a notification with no sound."),
            Field::bool("telegramProtectContent", "Protect Forwarding/Saving")
                .help("If enabled, the bot messages in Telegram will be protected from forwarding and saving."),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        // `??`: only a missing/null value falls back
        let present = |k: &str| config.get(k).filter(|v| !v.is_null()).cloned();
        let url = present("telegramServerUrl").map(|_| cfg_str(config, "telegramServerUrl"));
        let url = url.unwrap_or_else(|| {
            crate::util::api("https://api.telegram.org")
                .trim_end_matches('/')
                .to_string()
        });

        let mut params = JsonMap::new();
        if let Some(v) = config.get("telegramChatID") {
            params.insert("chat_id".into(), v.clone());
        }
        params.insert("text".into(), json!(ctx.msg));
        params.insert(
            "disable_notification".into(),
            present("telegramSendSilently").unwrap_or(json!(false)),
        );
        params.insert(
            "protect_content".into(),
            present("telegramProtectContent").unwrap_or(json!(false)),
        );
        params.insert("link_preview_options".into(), json!({"is_disabled": true}));
        if cfg_bool(config, "telegramMessageThreadID") {
            params.insert(
                "message_thread_id".into(),
                config
                    .get("telegramMessageThreadID")
                    .cloned()
                    .unwrap_or_default(),
            );
        }
        if cfg_bool(config, "telegramUseTemplate") {
            let mode = cfg_str(config, "telegramTemplateParseMode");
            let template = cfg_template(config, "telegramTemplate")?;
            let text = if mode == "MarkdownV2" {
                render_markdown_v2(&template, ctx)?
            } else {
                render_template(&template, ctx)?
            };
            params.insert("text".into(), json!(text));
            if mode != "plain"
                && let Some(v) = present("telegramTemplateParseMode")
            {
                params.insert("parse_mode".into(), v);
            }
        }
        let endpoint = format!(
            "{url}/bot{}/sendMessage",
            cfg_str(config, "telegramBotToken")
        );
        post_json(&ctx.http, &endpoint, &Value::Object(params)).await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[test]
    fn escapes_markdown_v2() {
        assert_eq!(
            escape_md("a_b*c[d](e)~f>g#h+i-j=k|l{m}n.o!p\\"),
            "a\\_b\\*c\\[d\\]\\(e\\)\\~f\\>g\\#h\\+i\\-j\\=k\\|l\\{m\\}n\\.o\\!p\\\\"
        );
        assert_eq!(escape_md("db`primary"), "db\\`primary");
    }

    #[tokio::test]
    async fn test_message_default_server() {
        let m = mock(200, r#"{"ok":true}"#).await;
        let c = cfg(json!({"telegramBotToken": "123:abc", "telegramChatID": "-100"}));
        assert_eq!(
            Telegram.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!(
            (r.method.as_str(), r.path()),
            ("POST", "/bot123:abc/sendMessage")
        );
        assert_eq!(
            r.json(),
            json!({"chat_id": "-100", "text": "ruptime Testing", "disable_notification": false,
                "protect_content": false, "link_preview_options": {"is_disabled": true}})
        );
    }

    #[tokio::test]
    async fn custom_server_thread_and_html_template() {
        let m = mock(200, r#"{"ok":true}"#).await;
        let c = cfg(
            json!({"telegramBotToken": "t", "telegramChatID": 5, "telegramServerUrl": m.url,
            "telegramMessageThreadID": "9", "telegramSendSilently": true, "telegramUseTemplate": true,
            "telegramTemplateParseMode": "HTML", "telegramTemplate": "<b>{{ name }}</b> {{ msg }}"}),
        );
        Telegram.send(&c, &ctx_down()).await.ok();
        let j = m.one().json();
        assert_eq!(
            j["text"],
            "<b>My Site</b> [My Site] [🔴 Down] connection refused"
        );
        assert_eq!(j["parse_mode"], "HTML");
        assert_eq!(j["message_thread_id"], "9");
        assert_eq!(j["disable_notification"], true);
        assert_eq!(j["chat_id"], 5);
    }

    #[tokio::test]
    async fn markdown_v2_escapes_values() {
        let m = mock(200, r#"{"ok":true}"#).await;
        let c = cfg(
            json!({"telegramBotToken": "t", "telegramChatID": "1", "telegramServerUrl": m.url,
            "telegramUseTemplate": true, "telegramTemplateParseMode": "MarkdownV2",
            "telegramTemplate": "*{{ monitorJSON.name }}* {{ hostnameOrURL }} {{ heartbeatJSON.msg }}"}),
        );
        let mut ctx = ctx_up();
        if let Some(mon) = ctx.monitor.as_mut() {
            mon.name = "my-site.v2".into();
        }
        Telegram.send(&c, &ctx).await.ok();
        assert_eq!(
            m.one().json()["text"],
            "*my\\-site\\.v2* https://example\\.com 200 \\- OK"
        );
        // test send: escaped placeholders, plain mode sends no parse_mode
        let c2 = cfg(
            json!({"telegramBotToken": "t", "telegramChatID": "1", "telegramServerUrl": m.url,
            "telegramUseTemplate": true, "telegramTemplateParseMode": "MarkdownV2", "telegramTemplate": "{{ name }} {{ hostnameOrURL }}"}),
        );
        Telegram.send(&c2, &ctx_test()).await.ok();
        assert_eq!(
            m.reqs()[1].json()["text"],
            "Monitor Name not available testing\\.hostname"
        );
    }

    #[tokio::test]
    async fn plain_template_has_no_parse_mode() {
        let m = mock(200, r#"{"ok":true}"#).await;
        let c = cfg(
            json!({"telegramBotToken": "t", "telegramChatID": "1", "telegramServerUrl": m.url,
            "telegramUseTemplate": true, "telegramTemplateParseMode": "plain", "telegramTemplate": "x"}),
        );
        Telegram.send(&c, &ctx_test()).await.ok();
        let j = m.one().json();
        assert_eq!(j["text"], "x");
        assert!(j.get("parse_mode").is_none());
    }
}

#[cfg(test)]
mod markdown_time_tests {
    use super::*;
    use crate::testutil::*;

    #[test]
    fn derived_times_are_escaped_too() {
        let ctx = NotifyContext {
            timezone: "Europe/Vienna".into(),
            ..ctx_down()
        };
        let out = render_markdown_v2(
            "{{ heartbeatJSON.localDateTime }} ({{ heartbeatJSON.timezone }})",
            &ctx,
        );
        assert_eq!(
            out.ok().as_deref(),
            Some(r"2026\-01\-02 04:04:05 (Europe/Vienna)")
        );
        assert_eq!(
            crate::util::local_time(&ctx),
            Some(("Europe/Vienna".into(), "2026-01-02 04:04:05".into()))
        );
    }
}
