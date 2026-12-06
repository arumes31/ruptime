//! Notification provider `signal`. Upstream: server/notification-providers/signal.js
//! Posts to a signal-cli REST API (`/v2/send`), like upstream; no local process is spawned.
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{
    SENT, cfg_bool, cfg_str, cfg_template, post_json, render_template,
};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::copy_keys;

pub struct Signal;

#[async_trait]
impl Notifier for Signal {
    fn id(&self) -> &'static str {
        "signal"
    }
    fn name(&self) -> &'static str {
        "Signal"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::url("signalURL", "Post URL").required().help(
                "You need to have a signal client with REST API. You can check this URL to view how to set one up: https://github.com/bbernhard/signal-cli-rest-api",
            ),
            Field::text("signalNumber", "Number").required(),
            Field::text("signalRecipients", "Recipients")
                .required()
                .help("IMPORTANT: You cannot mix groups and numbers in recipients!"),
            Field::bool("signalUseTemplate", "Use custom message template").help(
                "If enabled, the message will be sent using a custom template. You can use Liquid templating to customize the notification format.",
            ),
            Field::textarea("signalTemplate", "Message Template")
                .required()
                .show_when("signalUseTemplate", &["true"])
                .placeholder("Signal Alert{% if monitorJSON %} - {{ monitorJSON['name'] }}{% endif %}\n\n{{ msg }}"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let message = if cfg_bool(config, "signalUseTemplate") {
            render_template(&cfg_template(config, "signalTemplate")?, ctx)?
        } else {
            ctx.msg.clone()
        };
        let recipients: Vec<String> = cfg_str(config, "signalRecipients")
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
            .split(',')
            .map(String::from)
            .collect();
        let mut data = JsonMap::new();
        data.insert("message".into(), json!(message));
        copy_keys(&mut data, config, &[("number", "signalNumber")]);
        data.insert("recipients".into(), json!(recipients));
        post_json(
            &ctx.http,
            &cfg_str(config, "signalURL"),
            &Value::Object(data),
        )
        .await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn test_message() {
        let m = mock(201, "").await;
        let c = cfg(
            json!({"signalURL": format!("{}/v2/send", m.url), "signalNumber": "+491",
            "signalRecipients": "+492, +493\n"}),
        );
        assert_eq!(
            Signal.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/v2/send"));
        assert_eq!(
            r.json(),
            json!({"message": "ruptime Testing", "number": "+491", "recipients": ["+492", "+493"]})
        );
    }

    #[tokio::test]
    async fn template_down() {
        let m = mock(201, "").await;
        let c = cfg(
            json!({"signalURL": format!("{}/v2/send", m.url), "signalNumber": "+491",
            "signalRecipients": "group.abc", "signalUseTemplate": true, "signalTemplate": "{{ status }} {{ name }}"}),
        );
        Signal.send(&c, &ctx_down()).await.ok();
        assert_eq!(m.one().json()["message"], "🔴 Down My Site");
    }
    #[tokio::test]
    async fn empty_template_is_an_error() {
        let m = mock(201, "").await;
        let c = cfg(
            json!({"signalURL": m.url, "signalNumber": "+491", "signalRecipients": "g", "signalUseTemplate": true}),
        );
        let e = Signal.send(&c, &ctx_down()).await.err();
        assert_eq!(
            e.map(|e| e.to_string()).as_deref(),
            Some("The message template is empty")
        );
        assert!(m.reqs().is_empty());
    }
}
