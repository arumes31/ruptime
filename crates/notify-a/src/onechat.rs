//! Notification provider `OneChat`. Upstream: server/notification-providers/onechat.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Onechat;

const URL: &str = "https://chat-api.one.th/message/api/v1/push_message";

#[async_trait]
impl Notifier for Onechat {
    fn id(&self) -> &'static str {
        "OneChat"
    }
    fn name(&self) -> &'static str {
        "OneChat"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("accessToken", "OneChat Access Token").required(),
            Field::text("recieverId", "OneChat User ID or Group ID").required(),
            Field::text("botId", "OneChat Bot ID").required(),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        send_to(URL, config, ctx).await
    }
}

async fn send_to(url: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let message = match &ctx.heartbeat {
        None => "Test Successful!".to_string(),
        Some(_) => {
            let label = match nu::status(ctx) {
                Some(Status::Down) => "[🔴 Down]",
                Some(Status::Up) => "[🟢 Up]",
                _ => return Ok(nu::SENT.into()),
            };
            let hb = nu::ctx_heartbeat_json(ctx);
            let s = |k: &str| {
                hb.get(k)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            let name = ctx
                .monitor
                .as_ref()
                .map(|m| m.name.as_str())
                .unwrap_or_default();
            format!(
                "ruptime Alert:\n{label}\nName: {name}\n{}\nTime ({}): {}",
                s("msg"),
                s("timezone"),
                s("localDateTime")
            )
        }
    };
    let body = json!({"to": config.get("recieverId"), "bot_id": config.get("botId"), "type": "text", "message": message});
    let resp = ctx
        .http
        .post(url)
        .header(
            "Authorization",
            format!("Bearer {}", cfg_str(config, "accessToken")),
        )
        .json(&body)
        .send()
        .await
        .map_err(|e| nu::axios_error(&e))?;
    if !resp.status().is_success() {
        let data = nu::json_body(resp).await.unwrap_or_default();
        let msg = data
            .get("message")
            .and_then(Value::as_str)
            .filter(|m| !m.is_empty())
            .unwrap_or("Unknown API error occurred.");
        anyhow::bail!("OneChat API Error: {msg}");
    }
    Ok(nu::SENT.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    fn c() -> JsonMap {
        cfg(json!({"accessToken": "t", "recieverId": "U1", "botId": "B1"}))
    }

    #[tokio::test]
    async fn test_down_up() {
        let m = mock(200, "{}").await;
        assert_eq!(
            send_to(&m.url, &c(), &test_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        send_to(&m.url, &c(), &down_ctx()).await.ok();
        send_to(&m.url, &c(), &up_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(r[0].header("authorization"), "Bearer t");
        assert_eq!(
            r[0].json(),
            json!({"to": "U1", "bot_id": "B1", "type": "text", "message": "Test Successful!"})
        );
        assert_eq!(
            r[1].json()["message"],
            "ruptime Alert:\n[🔴 Down]\nName: My Site\nbeat msg\nTime (UTC): 2023-11-14 22:13:20"
        );
        assert!(
            r[2].json()["message"]
                .as_str()
                .unwrap_or_default()
                .starts_with("ruptime Alert:\n[🟢 Up]")
        );
    }

    #[tokio::test]
    async fn api_error() {
        let m = mock(400, r#"{"message":"invalid bot"}"#).await;
        let e = send_to(&m.url, &c(), &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("OneChat API Error: invalid bot"));
    }
}
