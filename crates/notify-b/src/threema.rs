//! Notification provider `threema`. Upstream: server/notification-providers/threema.js
//! Basic mode (server-side encryption) only, like upstream.
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{axios_error, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};

use crate::util::api;

pub struct Threema;

/// Upstream `handleApiError` for an HTTP error status.
fn api_error(status: u16) -> String {
    match status {
        400 => "Invalid recipient identity or account not set up for basic mode (400).".into(),
        401 => "Incorrect API identity or secret (401).".into(),
        402 => "No credits remaining (402).".into(),
        404 => "Recipient not found (404).".into(),
        413 => "Message is too long (413).".into(),
        500 => "Temporary internal server error (500).".into(),
        s => format!("Request failed with status code {s}"),
    }
}

#[async_trait]
impl Notifier for Threema {
    fn id(&self) -> &'static str {
        "threema"
    }
    fn name(&self) -> &'static str {
        "Threema"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::select(
                "threemaRecipientType",
                "Recipient Type",
                &[("identity", "Threema-ID"), ("phone", "Phone Number"), ("email", "Email Address")],
            )
            .required(),
            Field::text("threemaRecipient", "Recipient")
                .required()
                .help("Threema-ID: 8 characters. Phone Number: E.164, without leading +. Or an Email Address."),
            Field::text("threemaSenderIdentity", "Gateway-ID").required().help("8 characters, usually starts with *"),
            Field::password("threemaSecret", "Gateway-ID Secret").required().help(
                "Note: This integration uses Threema Gateway in basic mode (server-based encryption). Further details can be found at https://gateway.threema.ch/en/developer/api.",
            ),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let recipient_key = match cfg_str(config, "threemaRecipientType").as_str() {
            "identity" => "to",
            "phone" => "phone",
            "email" => "email",
            other => {
                let other = if config.get("threemaRecipientType").is_none() {
                    "undefined"
                } else {
                    other
                };
                anyhow::bail!("Unsupported recipient type: {other}");
            }
        };
        let body = url::form_urlencoded::Serializer::new(String::new())
            .append_pair("from", &cfg_str(config, "threemaSenderIdentity"))
            .append_pair("secret", &cfg_str(config, "threemaSecret"))
            .append_pair("text", &ctx.msg)
            .append_pair(recipient_key, &cfg_str(config, "threemaRecipient"))
            .finish();
        let resp = ctx
            .http
            .post(api("https://msgapi.threema.ch/send_simple"))
            .header("accept", "*/*")
            .header(
                "content-type",
                "application/x-www-form-urlencoded; charset=utf-8",
            )
            .body(body)
            .send()
            .await
            .map_err(|e| axios_error(&e))?;
        if !resp.status().is_success() {
            anyhow::bail!(api_error(resp.status().as_u16()));
        }
        Ok("Threema notification sent successfully.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use serde_json::json;

    fn conf(kind: &str) -> JsonMap {
        cfg(
            json!({"threemaRecipientType": kind, "threemaRecipient": "ABCDEFGH", "threemaSenderIdentity": "*RUPT123",
            "threemaSecret": "s"}),
        )
    }

    #[tokio::test]
    async fn sends_form() {
        let m = mock(200, "msgid").await;
        let ok = Threema.send(&conf("identity"), &ctx_down()).await.ok();
        assert_eq!(
            ok.as_deref(),
            Some("Threema notification sent successfully.")
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/send_simple"));
        assert_eq!(
            r.header("content-type"),
            "application/x-www-form-urlencoded; charset=utf-8"
        );
        assert_eq!(r.header("accept"), "*/*");
        let f = r.form();
        assert_eq!(f[0], ("from".into(), "*RUPT123".into()));
        assert_eq!(
            f[2],
            (
                "text".into(),
                "[My Site] [🔴 Down] connection refused".into()
            )
        );
        assert_eq!(f[3], ("to".into(), "ABCDEFGH".into()));
    }

    #[tokio::test]
    async fn phone_and_errors() {
        let m = mock(402, "").await;
        let e = Threema
            .send(&conf("phone"), &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("No credits remaining (402)."));
        assert_eq!(m.one().form()[3].0, "phone");
        let e = Threema
            .send(&cfg(json!({})), &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("Unsupported recipient type: undefined"));
    }
}
