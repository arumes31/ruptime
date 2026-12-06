//! Notification provider `openwa`. Upstream: server/notification-providers/openwa.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_bool, cfg_str, render_template, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Openwa;

/// JS `s.replace(/([^/])\/+$/, "$1")`: drop trailing slashes unless the string is only slashes.
pub(crate) fn trim_trailing_slashes(s: &str) -> &str {
    let t = s.trim_end_matches('/');
    if t.is_empty() { s } else { t }
}

/// JS `encodeURIComponent`.
pub(crate) fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[async_trait]
impl Notifier for Openwa {
    fn id(&self) -> &'static str {
        "openwa"
    }
    fn name(&self) -> &'static str {
        "WhatsApp (OpenWA)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::url("openwaApiUrl", "API URL")
                .required()
                .placeholder("http://localhost:2785/")
                .help("Your OpenWA Instance URL."),
            Field::password("openwaApiKey", "API Key").required().help("API key used for your OpenWA instance."),
            Field::text("openwaSession", "Session")
                .required()
                .placeholder("default")
                .help("Session ID used by OpenWA to send notifications."),
            Field::text("openwaChatId", "Chat ID (Phone Number / Contact ID / Group ID)").required().help(
                "The phone number with the international prefix, but without the plus sign at the start (00117612345678@c.us), the Contact ID (123456789012345678@g.us) or the Group ID (1234567890@lid). You can send to multiple Chat IDs by separating them with commas.",
            ),
            Field::bool("openwaUseCustomMessage", "Custom Message (optional)")
                .help("Leave empty to use the default message."),
            Field::textarea("openwaCustomMessage", "Custom Message (optional)")
                .required()
                .show_when("openwaUseCustomMessage", &["true"])
                .placeholder("[{{ name }}] [{{ status }}]\n{{ msg }}"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let custom = cfg_str(config, "openwaCustomMessage");
        let text = if cfg_bool(config, "openwaUseCustomMessage") && !custom.trim().is_empty() {
            render_template(&custom, ctx)?
        } else {
            ctx.msg.clone()
        };
        let chat_ids: Vec<String> = cfg_str(config, "openwaChatId")
            .split(',')
            .map(|id| id.trim().to_string())
            .filter(|id| !id.is_empty())
            .collect();
        if chat_ids.is_empty() {
            anyhow::bail!("No valid OpenWA chat ID found.");
        }
        let url = format!(
            "{}/api/sessions/{}/messages/send-text",
            trim_trailing_slashes(&cfg_str(config, "openwaApiUrl")),
            encode_uri_component(&cfg_str(config, "openwaSession"))
        );
        for chat_id in chat_ids {
            send(
                ctx.http
                    .post(&url)
                    .header("Accept", "application/json")
                    .header("X-Api-Key", cfg_str(config, "openwaApiKey"))
                    .json(&json!({"chatId": chat_id, "text": text})),
            )
            .await?;
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn sends_to_each_chat() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"openwaApiUrl": format!("{}//", m.url), "openwaApiKey": "k", "openwaSession": "my s",
            "openwaChatId": " 1@c.us, ,2@g.us "}),
        );
        assert_eq!(
            Openwa.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.reqs();
        assert_eq!(r.len(), 2);
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/api/sessions/my%20s/messages/send-text")
        );
        assert_eq!(r[0].header("x-api-key"), "k");
        assert_eq!(
            r[0].json(),
            json!({"chatId": "1@c.us", "text": "ruptime Testing"})
        );
        assert_eq!(r[1].json()["chatId"], "2@g.us");
    }

    #[tokio::test]
    async fn custom_message_down() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"openwaApiUrl": m.url, "openwaSession": "default", "openwaChatId": "1@c.us",
            "openwaUseCustomMessage": true, "openwaCustomMessage": "[{{ name }}] [{{ status }}]"}),
        );
        Openwa.send(&c, &ctx_down()).await.ok();
        assert_eq!(m.one().json()["text"], "[My Site] [🔴 Down]");
    }

    #[tokio::test]
    async fn no_chat_id() {
        let c = cfg(json!({"openwaApiUrl": "http://127.0.0.1:9", "openwaChatId": " , "}));
        let e = Openwa
            .send(&c, &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("No valid OpenWA chat ID found."));
    }

    #[test]
    fn helpers() {
        assert_eq!(trim_trailing_slashes("http://x///"), "http://x");
        assert_eq!(trim_trailing_slashes("/"), "/");
        assert_eq!(encode_uri_component("a b/c?é"), "a%20b%2Fc%3F%C3%A9");
    }
}
