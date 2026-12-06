//! Notification provider `SMSPlanet`. Upstream: server/notification-providers/sms-planet.js
use reqwest::multipart::Form;
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_str, json_body, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::Value;

use crate::util::api;

pub struct SmsPlanet;

#[async_trait]
impl Notifier for SmsPlanet {
    fn id(&self) -> &'static str {
        "SMSPlanet"
    }
    fn name(&self) -> &'static str {
        "SMSPlanet.pl"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("smsplanetApiToken", "Token for the SMSPlanet API").required(),
            Field::textarea("smsplanetPhoneNumbers", "Phone numbers")
                .required()
                .placeholder("Example: +48123456789,+48111222333"),
            Field::text("smsplanetSenderName", "Sender name")
                .help("Needs to be approved in the client panel"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        // axios turns the object into multipart fields, skipping undefined values
        let mut form = Form::new();
        for (field, key) in [
            ("from", "smsplanetSenderName"),
            ("to", "smsplanetPhoneNumbers"),
        ] {
            if config.get(key).is_some() {
                form = form.text(field, cfg_str(config, key));
            }
        }
        form = form.text("msg", ctx.msg.replacen('🔴', "❌", 1));
        let req = ctx
            .http
            .post(api("https://api2.smsplanet.pl/sms"))
            .bearer_auth(cfg_str(config, "smsplanetApiToken"))
            .multipart(form);
        let data = json_body(send(req).await?).await?;
        let ok = match data.get("messageId") {
            None | Some(Value::Null | Value::Bool(false)) => false,
            Some(Value::String(s)) => !s.is_empty(),
            Some(Value::Number(n)) => n.as_f64() != Some(0.0),
            Some(_) => true,
        };
        if !ok {
            let err = match data.get("errorMsg") {
                None | Some(Value::Null) => {
                    "SMSPlanet server did not respond with the expected result".to_string()
                }
                Some(Value::String(s)) => s.clone(),
                Some(v) => v.to_string(),
            };
            anyhow::bail!("{err}");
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
    async fn sends_multipart() {
        let m = mock(200, r#"{"messageId":123}"#).await;
        let c = cfg(
            json!({"smsplanetApiToken": "tok", "smsplanetPhoneNumbers": "+48123", "smsplanetSenderName": "ruptime"}),
        );
        assert_eq!(
            SmsPlanet.send(&c, &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/sms"));
        assert_eq!(r.header("authorization"), "Bearer tok");
        assert!(r.header("content-type").starts_with("multipart/form-data"));
        let t = r.text();
        assert!(t.contains("name=\"from\"\r\n\r\nruptime"));
        assert!(t.contains("name=\"to\"\r\n\r\n+48123"));
        assert!(t.contains("name=\"msg\"\r\n\r\n[My Site] [❌ Down] connection refused"));
    }

    #[tokio::test]
    async fn error_msg() {
        let _m = mock(200, r#"{"errorMsg":"bad token"}"#).await;
        let e = SmsPlanet
            .send(&cfg(json!({})), &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("bad token"));
    }
}
