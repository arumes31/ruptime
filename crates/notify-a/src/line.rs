//! Notification provider `line`. Upstream: server/notification-providers/line.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

const BASE: &str = "https://api.line.me";

pub struct Line;

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let text = match &ctx.heartbeat {
        None => "Test Successful!".to_string(),
        Some(h) => {
            let label = match h.status {
                Status::Down => "[🔴 Down]",
                Status::Up => "[✅ Up]",
                _ => return Ok(nu::SENT.into()),
            };
            let hb = nu::heartbeat_json(h, ctx);
            let name = ctx
                .monitor
                .as_ref()
                .map(|m| m.name.as_str())
                .unwrap_or_default();
            format!(
                "ruptime Alert: {label}\nName: {name} \n{}\nTime ({}): {}",
                hb["msg"].as_str().unwrap_or_default(),
                hb["timezone"].as_str().unwrap_or_default(),
                hb["localDateTime"].as_str().unwrap_or_default()
            )
        }
    };
    let body =
        json!({"to": config.get("lineUserID"), "messages": [{"type": "text", "text": text}]});
    let req = ctx
        .http
        .post(format!("{base}/v2/bot/message/push"))
        .header(
            "Authorization",
            format!("Bearer {}", cfg_str(config, "lineChannelAccessToken")),
        )
        .json(&body);
    nu::send(req).await?;
    Ok(nu::SENT.into())
}

#[async_trait]
impl Notifier for Line {
    fn id(&self) -> &'static str {
        "line"
    }
    fn name(&self) -> &'static str {
        "LINE Messenger"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password(
                "lineChannelAccessToken",
                "Channel access token (Long-lived)",
            )
            .required(),
            Field::text("lineUserID", "Your user ID").required(),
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
    async fn test_down_up() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"lineChannelAccessToken": "tok", "lineUserID": "U1"}));
        for ctx in [test_ctx(), down_ctx(), up_ctx()] {
            assert_eq!(
                send_to(&m.url, &c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/v2/bot/message/push")
        );
        assert_eq!(r[0].header("authorization"), "Bearer tok");
        assert_eq!(
            r[0].json(),
            json!({"to": "U1", "messages": [{"type": "text", "text": "Test Successful!"}]})
        );
        assert_eq!(
            r[1].json()["messages"][0]["text"],
            "ruptime Alert: [🔴 Down]\nName: My Site \nbeat msg\nTime (UTC): 2023-11-14 22:13:20"
        );
        assert!(
            r[2].json()["messages"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .starts_with("ruptime Alert: [✅ Up]\n")
        );
    }
}
