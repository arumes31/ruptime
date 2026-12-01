//! Notification provider `TurboSMTP`. Upstream: server/notification-providers/turbosmtp.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_opt, cfg_str, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

use crate::util::{api, copy_keys};

pub struct Turbosmtp;

/// Comma-separated list with each address trimmed.
fn trim_list(s: &str) -> String {
    s.split(',').map(str::trim).collect::<Vec<_>>().join(",")
}

#[async_trait]
impl Notifier for Turbosmtp {
    fn id(&self) -> &'static str {
        "TurboSMTP"
    }
    fn name(&self) -> &'static str {
        "TurboSMTP"
    }
    fn fields(&self) -> Vec<Field> {
        let sep = "Separate multiple email addresses with commas";
        vec![
            Field::password("turbosmtpConsumerKey", "Consumer Key").required(),
            Field::password("turbosmtpConsumerSecret", "Consumer Secret").required(),
            Field::select(
                "turbosmtpRegion",
                "Region",
                &[("us", "US (Default)"), ("eu", "EU")],
            )
            .required()
            .default_value("us"),
            Field::text("turbosmtpFromEmail", "From Email").required(),
            Field::text("turbosmtpToEmail", "To Email")
                .required()
                .help(sep),
            Field::text("turbosmtpCcEmail", "CC").help(sep),
            Field::text("turbosmtpBccEmail", "BCC").help(sep),
            Field::text("turbosmtpSubject", "Subject:")
                .default_value("Notification from Your ruptime")
                .help("leave blank for default subject"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let host = if cfg_str(config, "turbosmtpRegion") == "eu" {
            "api.eu.turbo-smtp.com"
        } else {
            "api.turbo-smtp.com"
        };
        let mut data = JsonMap::new();
        data.insert(
            "from".into(),
            json!(cfg_str(config, "turbosmtpFromEmail").trim()),
        );
        copy_keys(&mut data, config, &[("to", "turbosmtpToEmail")]);
        data.insert(
            "subject".into(),
            json!(
                cfg_opt(config, "turbosmtpSubject")
                    .unwrap_or_else(|| "Notification from Your ruptime".into())
            ),
        );
        data.insert("content".into(), json!(ctx.msg));
        if let Some(cc) = cfg_opt(config, "turbosmtpCcEmail") {
            data.insert("cc".into(), json!(trim_list(&cc)));
        }
        if let Some(bcc) = cfg_opt(config, "turbosmtpBccEmail") {
            data.insert("bcc".into(), json!(trim_list(&bcc)));
        }
        let req = ctx
            .http
            .post(api(&format!("https://{host}/api/v2/mail/send")))
            .header("consumerKey", cfg_str(config, "turbosmtpConsumerKey"))
            .header("consumerSecret", cfg_str(config, "turbosmtpConsumerSecret"))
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
    async fn sends_mail() {
        let m = mock(200, r#"{"message":"OK"}"#).await;
        let c = cfg(
            json!({"turbosmtpConsumerKey": "ck", "turbosmtpConsumerSecret": "cs", "turbosmtpRegion": "eu",
            "turbosmtpFromEmail": " from@x.io ", "turbosmtpToEmail": "a@x.io", "turbosmtpCcEmail": "b@x.io , c@x.io",
            "turbosmtpSubject": ""}),
        );
        assert_eq!(
            Turbosmtp.send(&c, &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/api/v2/mail/send"));
        assert_eq!(r.header("consumerkey"), "ck");
        assert_eq!(r.header("consumersecret"), "cs");
        assert_eq!(
            r.json(),
            json!({"from": "from@x.io", "to": "a@x.io", "subject": "Notification from Your ruptime",
                "content": "[My Site] [🔴 Down] connection refused", "cc": "b@x.io,c@x.io"})
        );
    }
}
