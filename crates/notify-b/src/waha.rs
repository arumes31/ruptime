//! Notification provider `waha`. Upstream: server/notification-providers/waha.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_opt, cfg_str, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Waha;

/// Upstream `.replace(/([^/])\/+$/, "$1")`: drop trailing slashes unless the string is only slashes.
pub(crate) fn trim_slashes(s: &str) -> &str {
    match s.trim_end_matches('/') {
        "" => s,
        t => t,
    }
}

#[async_trait]
impl Notifier for Waha {
    fn id(&self) -> &'static str {
        "waha"
    }
    fn name(&self) -> &'static str {
        "WhatsApp (WAHA)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::url("wahaApiUrl", "API URL")
                .required()
                .placeholder("http://localhost:3000/")
                .help("Your WAHA Instance URL."),
            Field::password("wahaApiKey", "API Key")
                .help("API Key is WHATSAPP_API_KEY environment variable value you used to run WAHA."),
            Field::text("wahaSession", "Session").required().placeholder("default").help(
                "From this session WAHA sends notifications to Chat ID. You can find it in WAHA Dashboard.",
            ),
            Field::text("wahaChatId", "Chat ID (Phone Number / Contact ID / Group ID)").required().help(
                "The phone number with the international prefix, but without the plus sign at the start (00117612345678), the Contact ID (00117612345678@c.us) or the Group ID (123456789012345678@g.us). Notifications are sent to this Chat ID from WAHA Session.",
            ),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let url = format!(
            "{}/api/sendText",
            trim_slashes(&cfg_str(config, "wahaApiUrl"))
        );
        let data = json!({
            "session": config.get("wahaSession"),
            "chatId": config.get("wahaChatId"),
            "text": ctx.msg,
        });
        let mut req = ctx
            .http
            .post(url)
            .header("Accept", "application/json")
            .json(&data);
        // axios drops a header whose value is undefined
        if let Some(key) = cfg_opt(config, "wahaApiKey") {
            req = req.header("X-Api-Key", key);
        }
        send(req).await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[test]
    fn trims() {
        assert_eq!(trim_slashes("http://h:3000//"), "http://h:3000");
        assert_eq!(trim_slashes("///"), "///");
    }

    #[tokio::test]
    async fn sends_text() {
        let m = mock(201, "{}").await;
        let c = cfg(
            json!({"wahaApiUrl": format!("{}/", m.url), "wahaApiKey": "k", "wahaSession": "default", "wahaChatId": "1@c.us"}),
        );
        assert_eq!(Waha.send(&c, &ctx_up()).await.ok().as_deref(), Some(SENT));
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/api/sendText"));
        assert_eq!(r.header("x-api-key"), "k");
        assert_eq!(r.header("accept"), "application/json");
        assert_eq!(
            r.json(),
            json!({"session": "default", "chatId": "1@c.us", "text": "[My Site] [✅ Up] 200 - OK"})
        );
    }
    #[tokio::test]
    async fn no_api_key_header_without_key() {
        let m = mock(201, "{}").await;
        let c = cfg(json!({"wahaApiUrl": m.url, "wahaSession": "default", "wahaChatId": "1@c.us"}));
        Waha.send(&c, &ctx_up()).await.ok();
        assert!(!m.one().headers.contains_key("x-api-key"));
    }
}
