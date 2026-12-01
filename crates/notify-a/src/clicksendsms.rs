//! Notification provider `clicksendsms`. Upstream: server/notification-providers/clicksendsms.js
use base64::Engine as _;
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Clicksendsms;

const BASE: &str = "https://rest.clicksend.com";

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let auth = base64::engine::general_purpose::STANDARD.encode(format!(
        "{}:{}",
        cfg_str(config, "clicksendsmsLogin"),
        cfg_str(config, "clicksendsmsPassword")
    ));
    let data = json!({"messages": [{
        "body": ctx.msg.chars().filter(char::is_ascii).collect::<String>(),
        "to": config.get("clicksendsmsToNumber"),
        "source": "ruptime",
        "from": config.get("clicksendsmsSenderName"),
    }]});
    let req = ctx
        .http
        .post(format!("{base}/v3/sms/send"))
        .header("Authorization", format!("Basic {auth}"))
        .header("Accept", "text/json")
        .json(&data);
    let resp = nu::json_body(nu::send(req).await?).await?;
    let status = resp
        .pointer("/data/messages/0/status")
        .unwrap_or(&Value::Null);
    if status != "SUCCESS" {
        let shown = status
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| "undefined".into());
        anyhow::bail!("Something gone wrong. Api returned {shown}.");
    }
    Ok(nu::SENT.into())
}

#[async_trait]
impl Notifier for Clicksendsms {
    fn id(&self) -> &'static str {
        "clicksendsms"
    }
    fn name(&self) -> &'static str {
        "ClickSend SMS"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("clicksendsmsLogin", "API Username")
                .required()
                .help("You can get API Username and API Key from https://dashboard.clicksend.com/#/account/subaccount"),
            Field::password("clicksendsmsPassword", "API Key").required(),
            Field::text("clicksendsmsToNumber", "Recipient Number").required(),
            Field::text("clicksendsmsSenderName", "From Name/Number"),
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

    fn c() -> JsonMap {
        cfg(
            json!({"clicksendsmsLogin": "u", "clicksendsmsPassword": "p", "clicksendsmsToNumber": "+61", "clicksendsmsSenderName": "ruptime"}),
        )
    }

    #[tokio::test]
    async fn sends_sms() {
        let m = mock(200, r#"{"data":{"messages":[{"status":"SUCCESS"}]}}"#).await;
        for ctx in [test_ctx(), up_ctx()] {
            assert_eq!(
                send_to(&m.url, &c(), &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/v3/sms/send")
        );
        assert_eq!(r[0].header("authorization"), "Basic dTpw");
        assert_eq!(r[0].header("accept"), "text/json");
        assert_eq!(
            r[0].json(),
            json!({"messages": [{"body": "Test message", "to": "+61", "source": "ruptime", "from": "ruptime"}]})
        );
        assert_eq!(
            r[1].json()["messages"][0]["body"],
            "[My Site] [ Up] beat msg"
        );
    }

    #[tokio::test]
    async fn api_status_error() {
        let m = mock(
            200,
            r#"{"data":{"messages":[{"status":"INVALID_RECIPIENT"}]}}"#,
        )
        .await;
        let e = send_to(&m.url, &c(), &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some("Something gone wrong. Api returned INVALID_RECIPIENT.")
        );
    }
}
