//! Notification provider `HeiiOnCall`. Upstream: server/notification-providers/heii-oncall.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::Value;

const BASE: &str = "https://heiioncall.com";

pub struct HeiiOnCall;

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let mut payload = match nu::ctx_heartbeat_json(ctx) {
        Value::Object(o) => o,
        _ => JsonMap::new(),
    };
    if let (Some(base_url), Some(m)) = (
        ctx.base_url.as_deref().filter(|b| !b.is_empty()),
        &ctx.monitor,
    ) {
        payload.insert(
            "url".into(),
            format!("{base_url}/dashboard/{}", m.id).into(),
        );
    }
    let heii_url = format!(
        "{base}/triggers/{}/",
        cfg_str(config, "heiiOnCallTriggerId")
    );
    let action = match nu::status(ctx) {
        None => {
            // Testing or general notification like certificate expiry
            payload.insert("msg".into(), ctx.msg.clone().into());
            "alert"
        }
        Some(Status::Down) => "alert",
        Some(Status::Up) => "resolve",
        // upstream returns undefined (no request) for other statuses
        Some(_) => return Ok(String::new()),
    };
    let req = ctx
        .http
        .post(format!("{heii_url}{action}"))
        .header("Accept", "application/json")
        .header(
            "Authorization",
            format!("Bearer {}", cfg_str(config, "heiiOnCallApiKey")),
        )
        .json(&payload);
    nu::send(req).await?;
    Ok(nu::SENT.into())
}

#[async_trait]
impl Notifier for HeiiOnCall {
    fn id(&self) -> &'static str {
        "HeiiOnCall"
    }
    fn name(&self) -> &'static str {
        "Heii On-Call"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("heiiOnCallApiKey", "API Key").required(),
            Field::password("heiiOnCallTriggerId", "Trigger ID").required(),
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
    use serde_json::json;

    #[tokio::test]
    async fn test_down_up() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"heiiOnCallApiKey": "key", "heiiOnCallTriggerId": "trig"}));
        let mut down = down_ctx();
        down.base_url = Some("https://ruptime.test".into());
        for ctx in [test_ctx(), down, up_ctx()] {
            assert_eq!(
                send_to(&m.url, &c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/triggers/trig/alert")
        );
        assert_eq!(r[0].header("authorization"), "Bearer key");
        assert_eq!(r[0].header("accept"), "application/json");
        assert_eq!(r[0].json(), json!({"msg": "Test message"}));
        assert_eq!(r[1].path(), "/triggers/trig/alert");
        assert_eq!(r[1].json()["url"], "https://ruptime.test/dashboard/1");
        assert_eq!(r[1].json()["status"], 0);
        assert_eq!(r[2].path(), "/triggers/trig/resolve");
        assert_eq!(r[2].json()["msg"], "beat msg");
    }
}
