//! Notification provider `Brevo`. Upstream: server/notification-providers/brevo.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::notify_util::{self as nu, cfg_opt, cfg_str};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Brevo;

const BASE: &str = "https://api.brevo.com";

fn emails(list: &str) -> Value {
    list.split(',')
        .map(|e| json!({"email": e.trim()}))
        .collect()
}

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let mut data = json!({
        "sender": {
            "email": cfg_str(config, "brevoFromEmail").trim(),
            "name": cfg_opt(config, "brevoFromName").unwrap_or_else(|| "Uptime Kuma".into()),
        },
        "to": [{"email": config.get("brevoToEmail")}],
        "subject": cfg_opt(config, "brevoSubject").unwrap_or_else(|| "Notification from Your Uptime Kuma".into()),
        "htmlContent": format!("<html><head></head><body><p>{}</p></body></html>", ctx.msg.replace('\n', "<br>")),
    });
    if let Value::Object(d) = &mut data {
        if let Some(cc) = cfg_opt(config, "brevoCcEmail") {
            d.insert("cc".into(), emails(&cc));
        }
        if let Some(bcc) = cfg_opt(config, "brevoBccEmail") {
            d.insert("bcc".into(), emails(&bcc));
        }
    }
    let req = ctx
        .http
        .post(format!("{base}/v3/smtp/email"))
        .header("Accept", "application/json")
        .header("api-key", cfg_str(config, "brevoApiKey"))
        .json(&data);
    let resp = nu::send(req).await?;
    if resp.status().as_u16() != 201 {
        anyhow::bail!("Unexpected status code: {}", resp.status().as_u16());
    }
    Ok(nu::SENT.into())
}

#[async_trait]
impl Notifier for Brevo {
    fn id(&self) -> &'static str {
        "Brevo"
    }
    fn name(&self) -> &'static str {
        "Brevo"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("brevoApiKey", "Brevo API Key").required(),
            Field::text("brevoFromEmail", "From Email").required(),
            Field::text("brevoFromName", "From Name").default_value("Uptime Kuma"),
            Field::text("brevoToEmail", "To Email").required(),
            Field::text("brevoCcEmail", "CC Email"),
            Field::text("brevoBccEmail", "BCC Email"),
            Field::text("brevoSubject", "Subject")
                .default_value("Notification from Your Uptime Kuma"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        send_to(BASE, config, ctx).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn sends_email() {
        let m = mock(201, r#"{"messageId":"x"}"#).await;
        let c = cfg(
            json!({"brevoApiKey": "k", "brevoFromEmail": " a@x.test ", "brevoToEmail": "b@x.test", "brevoCcEmail": "c@x.test, d@x.test"}),
        );
        for ctx in [test_ctx(), down_ctx()] {
            assert_eq!(
                send_to(&m.url, &c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/v3/smtp/email")
        );
        assert_eq!(r[0].header("api-key"), "k");
        assert_eq!(
            r[0].json(),
            json!({"sender": {"email": "a@x.test", "name": "Uptime Kuma"}, "to": [{"email": "b@x.test"}],
                "subject": "Notification from Your Uptime Kuma",
                "htmlContent": "<html><head></head><body><p>Test message</p></body></html>",
                "cc": [{"email": "c@x.test"}, {"email": "d@x.test"}]})
        );
        assert_eq!(
            r[1].json()["htmlContent"],
            "<html><head></head><body><p>[My Site] [🔴 Down] beat msg</p></body></html>"
        );
    }

    #[tokio::test]
    async fn non_201_fails() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"brevoFromEmail": "a@x.test"}));
        let e = send_to(&m.url, &c, &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("Unexpected status code: 200"));
    }
}
