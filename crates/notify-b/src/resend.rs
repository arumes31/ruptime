//! Notification provider `Resend`. Upstream: server/notification-providers/resend.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::notify_util::{SENT, cfg_opt, cfg_str, send};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::json;

use crate::util::api;

pub struct Resend;

const DEFAULT_SUBJECT: &str = "Notification from Your Uptime Kuma";

#[async_trait]
impl Notifier for Resend {
    fn id(&self) -> &'static str {
        "Resend"
    }
    fn name(&self) -> &'static str {
        "Resend"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("resendApiKey", "Resend API Key").required(),
            Field::text("resendFromEmail", "From Email").required(),
            Field::text("resendFromName", "From Name")
                .default_value("Uptime Kuma")
                .help("leave blank for default name"),
            Field::text("resendToEmail", "To Email").required(),
            Field::text("resendSubject", "Subject")
                .default_value(DEFAULT_SUBJECT)
                .help("Leave blank for default subject"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let email = cfg_str(config, "resendFromEmail").trim().to_string();
        let from_name = Some(cfg_str(config, "resendFromName").trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Uptime Kuma".into());
        let data = json!({
            "from": format!("{from_name} <{email}>"),
            "to": config.get("resendToEmail"),
            "subject": cfg_opt(config, "resendSubject").unwrap_or_else(|| DEFAULT_SUBJECT.into()),
            "text": ctx.msg,
        });
        let req = ctx
            .http
            .post(api("https://api.resend.com/emails"))
            .bearer_auth(cfg_str(config, "resendApiKey"))
            .json(&data);
        let resp = send(req).await?;
        if resp.status().as_u16() != 200 {
            anyhow::bail!("Unexpected status code: {}", resp.status().as_u16());
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn sends_email() {
        let m = mock(200, r#"{"id":"x"}"#).await;
        let c = cfg(
            json!({"resendApiKey": "re_1", "resendFromEmail": " a@b.c ", "resendToEmail": "d@e.f"}),
        );
        assert_eq!(
            Resend.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/emails"));
        assert_eq!(r.header("authorization"), "Bearer re_1");
        assert_eq!(
            r.json(),
            json!({"from": "Uptime Kuma <a@b.c>", "to": "d@e.f", "subject": DEFAULT_SUBJECT, "text": "Uptime Kuma Testing"})
        );
    }

    #[tokio::test]
    async fn non_200_success_is_error() {
        let _m = mock(202, "{}").await;
        let c = cfg(json!({"resendFromEmail": "a@b.c"}));
        let e = Resend
            .send(&c, &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("Unexpected status code: 202"));
    }
}
