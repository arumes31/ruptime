//! Notification provider `serwersms`. Upstream: server/notification-providers/serwersms.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_str, json_body, post_json};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::{api, copy_keys};

pub struct Serwersms;

/// JavaScript `String(value)` for a JSON value (`undefined` when missing).
fn js(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    }
}

/// JavaScript truthiness of a JSON value.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

#[async_trait]
impl Notifier for Serwersms {
    fn id(&self) -> &'static str {
        "serwersms"
    }
    fn name(&self) -> &'static str {
        "SerwerSMS.pl"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("serwersmsUsername", "API Username (incl. webapi_ prefix)").required(),
            Field::password("serwersmsPassword", "API Password").required(),
            Field::select("serwersmsRecipientType", "Recipient type", &[("phone", "Phone number"), ("group", "Group")]),
            Field::text("serwersmsPhoneNumber", "Phone number")
                .required()
                .show_when("serwersmsRecipientType", &["phone", ""]),
            Field::text("serwersmsGroupId", "Group ID")
                .required()
                .help(
                    "ID or group IDs in the Customer Panel. These identifiers can be downloaded using action groups / index or by copying them from the editing group in the Customer Panel.",
                )
                .show_when("serwersmsRecipientType", &["group"]),
            Field::text("serwersmsSenderName", "SMS Sender Name (registered via customer portal)"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let mut data = JsonMap::new();
        copy_keys(
            &mut data,
            config,
            &[
                ("username", "serwersmsUsername"),
                ("password", "serwersmsPassword"),
            ],
        );
        data.insert(
            "text".into(),
            json!(ctx.msg.chars().filter(char::is_ascii).collect::<String>()),
        );
        copy_keys(&mut data, config, &[("sender", "serwersmsSenderName")]);
        if cfg_str(config, "serwersmsRecipientType") == "group" {
            copy_keys(&mut data, config, &[("group_id", "serwersmsGroupId")]);
        } else {
            copy_keys(&mut data, config, &[("phone", "serwersmsPhoneNumber")]);
        }
        let resp = post_json(
            &ctx.http,
            &api("https://api2.serwersms.pl/messages/send_sms"),
            &Value::Object(data),
        )
        .await?;
        let body = json_body(resp).await?;
        if !body.get("success").is_some_and(truthy) {
            match body.get("error") {
                Some(e) if !e.is_null() => anyhow::bail!(
                    "SerwerSMS.pl API returned error code {} ({}) with error message: {}",
                    js(e.get("code")),
                    js(e.get("type")),
                    js(e.get("message"))
                ),
                _ => anyhow::bail!("SerwerSMS.pl API returned an unexpected response"),
            }
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn phone_strips_non_ascii() {
        let m = mock(200, r#"{"success":true}"#).await;
        let c = cfg(
            json!({"serwersmsUsername": "webapi_u", "serwersmsPassword": "p", "serwersmsPhoneNumber": "48500",
            "serwersmsSenderName": "ruptime", "serwersmsRecipientType": "phone"}),
        );
        assert_eq!(
            Serwersms.send(&c, &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!(
            (r.method.as_str(), r.path()),
            ("POST", "/messages/send_sms")
        );
        assert_eq!(
            r.json(),
            json!({"username": "webapi_u", "password": "p", "text": "[My Site] [ Down] connection refused",
                "sender": "ruptime", "phone": "48500"})
        );
    }

    #[tokio::test]
    async fn group_and_api_error() {
        let m = mock(
            200,
            r#"{"success":false,"error":{"code":1001,"type":"auth","message":"bad"}}"#,
        )
        .await;
        let c = cfg(json!({"serwersmsRecipientType": "group", "serwersmsGroupId": "g1"}));
        let e = Serwersms
            .send(&c, &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some("SerwerSMS.pl API returned error code 1001 (auth) with error message: bad")
        );
        assert_eq!(m.one().json()["group_id"], "g1");
    }

    #[tokio::test]
    async fn unexpected_response() {
        let _m = mock(200, "{}").await;
        let e = Serwersms
            .send(&cfg(json!({})), &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some("SerwerSMS.pl API returned an unexpected response")
        );
    }
}
