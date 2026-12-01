//! Notification provider `SMSPartner`. Upstream: server/notification-providers/smspartner.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_str, json_body, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

use crate::util::api;

pub struct Smspartner;

#[async_trait]
impl Notifier for Smspartner {
    fn id(&self) -> &'static str {
        "SMSPartner"
    }
    fn name(&self) -> &'static str {
        "SMS Partner"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("smspartnerApikey", "API Key")
                .required()
                .help("You can find your API key in your dashboard at my.smspartner.fr/dashboard/api"),
            Field::text("smspartnerPhoneNumber", "Phone number(s)").required().help(
                "The number must be in the international format +336xxxxxxxx, +496xxxxxxxx. Multiple numbers must be separated by ,",
            ),
            Field::text("smspartnerSenderName", "SMS Sender Name")
                .required()
                .help("Must be between 3..=11 regular characters"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        // SMSPartner accepts ASCII only and at most 639 characters
        let message: String = ctx.msg.chars().filter(char::is_ascii).take(639).collect();
        let sender: String = cfg_str(config, "smspartnerSenderName")
            .chars()
            .take(11)
            .collect();
        let data = json!({
            "apiKey": config.get("smspartnerApikey"),
            "sender": sender,
            "phoneNumbers": config.get("smspartnerPhoneNumber"),
            "message": message,
        });
        let req = ctx
            .http
            .post(api("https://api.smspartner.fr/v1/send"))
            .header("cache-control", "no-cache")
            .header("accept", "application/json")
            .json(&data);
        let resp = json_body(send(req).await?).await?;
        if resp["success"] != true {
            let status = &resp["response"]["status"];
            let status = status
                .as_str()
                .map(str::to_string)
                .unwrap_or_else(|| status.to_string());
            anyhow::bail!("Api returned {status}.");
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    fn conf() -> JsonMap {
        cfg(
            json!({"smspartnerApikey": "k", "smspartnerPhoneNumber": "+33600000000", "smspartnerSenderName": "ruptimeAlerts"}),
        )
    }

    #[tokio::test]
    async fn down() {
        let m = mock(200, r#"{"success":true}"#).await;
        assert_eq!(
            Smspartner.send(&conf(), &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/v1/send"));
        assert_eq!(r.header("cache-control"), "no-cache");
        assert_eq!(
            r.json(),
            json!({"apiKey": "k", "sender": "ruptimeAler", "phoneNumbers": "+33600000000",
                "message": "[My Site] [ Down] connection refused"})
        );
    }

    #[tokio::test]
    async fn api_failure() {
        let _m = mock(200, r#"{"success":false,"response":{"status":"error"}}"#).await;
        let e = Smspartner
            .send(&conf(), &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("Api returned error."));
    }
}
