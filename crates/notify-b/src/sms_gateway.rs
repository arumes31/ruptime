//! Notification provider `SMSGateway`. Upstream: server/notification-providers/sms-gateway.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_str, json_body, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct SmsGateway;

#[async_trait]
impl Notifier for SmsGateway {
    fn id(&self) -> &'static str {
        "SMSGateway"
    }
    fn name(&self) -> &'static str {
        "SMS Gateway"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::url("smsgatewayUrl", "Server URL")
                .required()
                .placeholder("http://localhost:8080")
                .help("The base URL of your SMS Gateway, without an API path."),
            Field::password("smsgatewayApiKey", "API Key").required(),
            Field::text("smsgatewayTo", "Phone Number(s)")
                .required()
                .placeholder("+15551234567, +15559876543")
                .help("Comma-separated list of recipient phone numbers in international format (e.g. +15551234567)"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let url = format!(
            "{}/api/v1/sms/send",
            cfg_str(config, "smsgatewayUrl").trim_end_matches('/')
        );
        let key = cfg_str(config, "smsgatewayApiKey");
        let to_list = cfg_str(config, "smsgatewayTo");
        let mut failures = vec![];
        for to in to_list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            let req = ctx
                .http
                .post(&url)
                .header("X-API-Key", &key)
                .json(&json!({"to": to, "body": ctx.msg}));
            // upstream stops at the first transport/HTTP error; keep going so one bad number doesn't block the rest
            let data = match async { json_body(send(req).await?).await }.await {
                Ok(d) => d,
                Err(e) => {
                    failures.push(format!("{to}: {e}"));
                    continue;
                }
            };
            // The gateway answers HTTP 200 even when the modem failed, so the body status is checked
            if data.get("status").and_then(Value::as_str) == Some("failed") {
                let msg = data
                    .get("message")
                    .and_then(Value::as_str)
                    .filter(|m| !m.is_empty());
                failures.push(format!("{to}: {}", msg.unwrap_or("unknown error")));
            }
        }
        if !failures.is_empty() {
            anyhow::bail!("Failed to send SMS to {}", failures.join("; "));
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn sends_per_recipient() {
        let m = mock(200, r#"{"status":"sent"}"#).await;
        let c = cfg(
            json!({"smsgatewayUrl": format!("{}//", m.url), "smsgatewayApiKey": "k", "smsgatewayTo": "+1, ,+2 "}),
        );
        assert_eq!(
            SmsGateway.send(&c, &ctx_up()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.reqs();
        assert_eq!(r.len(), 2);
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/api/v1/sms/send")
        );
        assert_eq!(r[0].header("x-api-key"), "k");
        assert_eq!(
            r[0].json(),
            json!({"to": "+1", "body": "[My Site] [✅ Up] 200 - OK"})
        );
        assert_eq!(r[1].json()["to"], "+2");
    }

    #[tokio::test]
    async fn failed_status_in_body() {
        let m = mock(200, r#"{"status":"failed","message":"no signal"}"#).await;
        let c = cfg(json!({"smsgatewayUrl": m.url, "smsgatewayTo": "+1,+2"}));
        let e = SmsGateway
            .send(&c, &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some("Failed to send SMS to +1: no signal; +2: no signal")
        );
    }
}
