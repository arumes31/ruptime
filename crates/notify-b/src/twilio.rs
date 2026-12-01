//! Notification provider `twilio`. Upstream: server/notification-providers/twilio.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_opt, cfg_str, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};

use crate::util::api;

pub struct Twilio;

#[async_trait]
impl Notifier for Twilio {
    fn id(&self) -> &'static str {
        "twilio"
    }
    fn name(&self) -> &'static str {
        "Twilio"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("twilioAccountSID", "Account SID").required(),
            Field::text("twilioApiKey", "Api Key (optional)").help(
                "The API key is optional but recommended. You can provide either Account SID and AuthToken from the may TwilioConsole page or Account SID and the pair of Api Key and Api Key secret",
            ),
            Field::text("twilioMessagingServiceSID", "Messaging Service SID (optional)"),
            Field::text("twilioAuthToken", "Auth Token / Api Key Secret").required(),
            Field::text("twilioFromNumber", "From Number").required(),
            Field::text("twilioToNumber", "To Number").required(),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let sid = cfg_str(config, "twilioAccountSID");
        let api_key = cfg_opt(config, "twilioApiKey").unwrap_or_else(|| sid.clone());
        let mut pairs = vec![
            ("To", cfg_str(config, "twilioToNumber")),
            ("From", cfg_str(config, "twilioFromNumber")),
            ("Body", ctx.msg.clone()),
        ];
        if let Some(ms) = cfg_opt(config, "twilioMessagingServiceSID") {
            pairs.push(("MessagingServiceSid", ms));
        }
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(pairs)
            .finish();
        let req = ctx
            .http
            .post(api(&format!(
                "https://api.twilio.com/2010-04-01/Accounts/{sid}/Messages.json"
            )))
            .header(
                "Content-Type",
                "application/x-www-form-urlencoded;charset=utf-8",
            )
            .basic_auth(api_key, Some(cfg_str(config, "twilioAuthToken")))
            .body(body);
        send(req).await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use serde_json::json;

    #[tokio::test]
    async fn sends_sms() {
        let m = mock(201, r#"{"sid":"SM1"}"#).await;
        let c = cfg(
            json!({"twilioAccountSID": "AC1", "twilioAuthToken": "tok", "twilioFromNumber": "+1",
            "twilioToNumber": "+2", "twilioMessagingServiceSID": "MG1"}),
        );
        assert_eq!(
            Twilio.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!(
            (r.method.as_str(), r.path()),
            ("POST", "/2010-04-01/Accounts/AC1/Messages.json")
        );
        assert_eq!(
            r.header("content-type"),
            "application/x-www-form-urlencoded;charset=utf-8"
        );
        // base64("AC1:tok")
        assert_eq!(r.header("authorization"), "Basic QUMxOnRvaw==");
        let f = r.form();
        assert_eq!(
            f,
            vec![
                ("To".into(), "+2".into()),
                ("From".into(), "+1".into()),
                ("Body".into(), "ruptime Testing".into()),
                ("MessagingServiceSid".into(), "MG1".into()),
            ]
        );
    }

    #[tokio::test]
    async fn api_key_is_used_for_auth() {
        let m = mock(201, "{}").await;
        let c = cfg(
            json!({"twilioAccountSID": "AC1", "twilioApiKey": "SK1", "twilioAuthToken": "sec"}),
        );
        Twilio.send(&c, &ctx_down()).await.ok();
        // base64("SK1:sec")
        assert_eq!(m.one().header("authorization"), "Basic U0sxOnNlYw==");
    }
}
