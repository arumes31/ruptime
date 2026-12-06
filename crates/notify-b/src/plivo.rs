//! Notification provider `plivo`. Upstream: server/notification-providers/plivo.js
use std::time::Duration;

use base64::Engine as _;
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_str, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::{api, copy_keys};

pub struct Plivo;

#[async_trait]
impl Notifier for Plivo {
    fn id(&self) -> &'static str {
        "plivo"
    }
    fn name(&self) -> &'static str {
        "Plivo"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("plivoAuthID", "Auth ID").required().help("Your Plivo Auth ID from the Plivo Console"),
            Field::password("plivoAuthToken", "Auth Token").required().help("Your Plivo Auth Token from the Plivo Console"),
            Field::text("plivoFromNumber", "From Number").required().placeholder("+15551234567").help(
                "The Plivo phone number to send from (e.g. +15551234567). SMS may also use an approved alphanumeric sender ID; voice calls require a Plivo phone number.",
            ),
            Field::text("plivoToNumber", "To Number")
                .required()
                .placeholder("+15559876543")
                .help("The destination phone number that receives the SMS or voice call (e.g. +15559876543)"),
            Field::select("plivoMessageType", "Message Type", &[("sms", "SMS"), ("call", "Voice Call")]).default_value("sms"),
            Field::url("plivoAnswerUrl", "Answer URL")
                .required()
                .placeholder("https://example.com/answer.xml")
                .help(
                    "URL that returns Plivo XML for the call. The alert text is appended as a ?message= query parameter, so your endpoint can return e.g. <Response><Speak>{message}</Speak></Response>.",
                )
                .show_when("plivoMessageType", &["call"]),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let id = cfg_str(config, "plivoAuthID");
        let auth = base64::engine::general_purpose::STANDARD
            .encode(format!("{id}:{}", cfg_str(config, "plivoAuthToken")));
        let base = format!("https://api.plivo.com/v1/Account/{id}");
        let mut data = JsonMap::new();
        let url = if cfg_str(config, "plivoMessageType") == "call" {
            let mut answer = url::Url::parse(&cfg_str(config, "plivoAnswerUrl"))
                .map_err(|_| anyhow::anyhow!("Invalid URL"))?;
            // URLSearchParams.set: replace any existing `message` parameter
            let kept: Vec<(String, String)> = answer
                .query_pairs()
                .into_owned()
                .filter(|(k, _)| k != "message")
                .collect();
            answer
                .query_pairs_mut()
                .clear()
                .extend_pairs(kept)
                .append_pair("message", &ctx.msg);
            copy_keys(
                &mut data,
                config,
                &[("from", "plivoFromNumber"), ("to", "plivoToNumber")],
            );
            data.insert("answer_url".into(), json!(answer.as_str()));
            data.insert("answer_method".into(), json!("GET"));
            format!("{base}/Call/")
        } else {
            copy_keys(
                &mut data,
                config,
                &[("src", "plivoFromNumber"), ("dst", "plivoToNumber")],
            );
            data.insert("text".into(), json!(ctx.msg));
            format!("{base}/Message/")
        };
        send(
            ctx.http
                .post(api(&url))
                .header("Authorization", format!("Basic {auth}"))
                .timeout(Duration::from_secs(10))
                .json(&Value::Object(data)),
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
    async fn sms() {
        let m = mock(202, "{}").await;
        let c = cfg(
            json!({"plivoAuthID": "MA1", "plivoAuthToken": "tok", "plivoFromNumber": "+1", "plivoToNumber": "+2",
            "plivoMessageType": "sms"}),
        );
        assert_eq!(
            Plivo.send(&c, &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!(
            (r.method.as_str(), r.path()),
            ("POST", "/v1/Account/MA1/Message/")
        );
        assert_eq!(r.header("authorization"), "Basic TUExOnRvaw==");
        assert_eq!(
            r.json(),
            json!({"src": "+1", "dst": "+2", "text": "[My Site] [🔴 Down] connection refused"})
        );
    }

    #[tokio::test]
    async fn call() {
        let m = mock(201, "{}").await;
        let c = cfg(
            json!({"plivoAuthID": "MA1", "plivoAuthToken": "tok", "plivoFromNumber": "+1", "plivoToNumber": "+2",
            "plivoMessageType": "call", "plivoAnswerUrl": "https://example.com/a.xml?x=1&message=old"}),
        );
        Plivo.send(&c, &ctx_test()).await.ok();
        let r = m.one();
        assert_eq!(r.path(), "/v1/Account/MA1/Call/");
        assert_eq!(
            r.json(),
            json!({"from": "+1", "to": "+2", "answer_url": "https://example.com/a.xml?x=1&message=ruptime+Testing",
                "answer_method": "GET"})
        );
    }
}
