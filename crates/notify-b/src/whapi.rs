//! Notification provider `whapi`. Upstream: server/notification-providers/whapi.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::notify_util::{SENT, cfg_opt, cfg_str, send};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::json;

use crate::util::api;
use crate::waha::trim_slashes;

pub struct Whapi;

#[async_trait]
impl Notifier for Whapi {
    fn id(&self) -> &'static str {
        "whapi"
    }
    fn name(&self) -> &'static str {
        "WhatsApp (Whapi)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("whapiApiUrl", "API URL").placeholder("https://gate.whapi.cloud/"),
            Field::password("whapiAuthToken", "Token").required(),
            Field::text("whapiRecipient", "Phone Number / Contact ID / Group ID").required().help(
                "The phone number with the international prefix, but without the plus sign at the start (00117612345678), the Contact ID (00117612345678@s.whatsapp.net) or the Group ID (123456789012345678@g.us).",
            ),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let base =
            cfg_opt(config, "whapiApiUrl").unwrap_or_else(|| api("https://gate.whapi.cloud/"));
        let data = json!({"to": config.get("whapiRecipient"), "body": ctx.msg});
        let req = ctx
            .http
            .post(format!("{}/messages/text", trim_slashes(&base)))
            .header("Accept", "application/json")
            .bearer_auth(cfg_str(config, "whapiAuthToken"))
            .json(&data);
        send(req).await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn sends_text_default_url() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"whapiAuthToken": "tok", "whapiRecipient": "123"}));
        assert_eq!(
            Whapi.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/messages/text"));
        assert_eq!(r.header("authorization"), "Bearer tok");
        assert_eq!(
            r.json(),
            json!({"to": "123", "body": "Uptime Kuma Testing"})
        );
    }
}
