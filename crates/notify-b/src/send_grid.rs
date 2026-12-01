//! Notification provider `SendGrid`. Upstream: server/notification-providers/send-grid.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_opt, cfg_str, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::api;

pub struct SendGrid;

const DEFAULT_SUBJECT: &str = "Notification from Your ruptime";

fn emails(list: &str) -> Value {
    list.split(',')
        .map(|e| json!({"email": e.trim()}))
        .collect()
}

#[async_trait]
impl Notifier for SendGrid {
    fn id(&self) -> &'static str {
        "SendGrid"
    }
    fn name(&self) -> &'static str {
        "SendGrid"
    }
    fn fields(&self) -> Vec<Field> {
        let sep = "Separate multiple email addresses with commas";
        vec![
            Field::password("sendgridApiKey", "SendGrid API Key").required(),
            Field::text("sendgridFromEmail", "From Email").required(),
            Field::text("sendgridToEmail", "To Email").required(),
            Field::text("sendgridCcEmail", "CC").help(sep),
            Field::text("sendgridBccEmail", "BCC").help(sep),
            Field::text("sendgridSubject", "Subject:")
                .default_value(DEFAULT_SUBJECT)
                .help("leave blank for default subject"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let mut personalizations = json!({"to": [{"email": config.get("sendgridToEmail")}]});
        if let Some(cc) = cfg_opt(config, "sendgridCcEmail") {
            personalizations["cc"] = emails(&cc);
        }
        if let Some(bcc) = cfg_opt(config, "sendgridBccEmail") {
            personalizations["bcc"] = emails(&bcc);
        }
        let data = json!({
            "personalizations": [personalizations],
            "from": {"email": cfg_str(config, "sendgridFromEmail").trim()},
            "subject": cfg_opt(config, "sendgridSubject").unwrap_or_else(|| DEFAULT_SUBJECT.into()),
            "content": [{"type": "text/plain", "value": ctx.msg}],
        });
        let req = ctx
            .http
            .post(api("https://api.sendgrid.com/v3/mail/send"))
            .bearer_auth(cfg_str(config, "sendgridApiKey"))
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
        let m = mock(202, "").await;
        let c = cfg(
            json!({"sendgridApiKey": "SG.x", "sendgridFromEmail": "a@b.c ", "sendgridToEmail": "t@b.c",
            "sendgridCcEmail": "c1@b.c, c2@b.c", "sendgridSubject": "Hi"}),
        );
        assert_eq!(
            SendGrid.send(&c, &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/v3/mail/send"));
        assert_eq!(r.header("authorization"), "Bearer SG.x");
        assert_eq!(
            r.json(),
            json!({
                "personalizations": [{"to": [{"email": "t@b.c"}], "cc": [{"email": "c1@b.c"}, {"email": "c2@b.c"}]}],
                "from": {"email": "a@b.c"},
                "subject": "Hi",
                "content": [{"type": "text/plain", "value": "[My Site] [🔴 Down] connection refused"}],
            })
        );
    }
}
