//! Notification provider `Flowtriq`. Upstream: server/notification-providers/flowtriq.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Flowtriq;

#[async_trait]
impl Notifier for Flowtriq {
    fn id(&self) -> &'static str {
        "Flowtriq"
    }
    fn name(&self) -> &'static str {
        "Flowtriq"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::url("flowtriqWebhookUrl", "Webhook URL")
                .required()
                .placeholder("https://app.flowtriq.com/api/webhooks/..."),
            Field::password("flowtriqApiKey", "API Key").placeholder("Optional"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let status = match nu::status(ctx) {
            Some(Status::Down) => "down",
            Some(Status::Up) => "up",
            _ => "info",
        };
        let name = ctx
            .monitor
            .as_ref()
            .map(|m| m.name.clone())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| "Unknown".into());
        let mut data =
            json!({"source": "uptime-kuma", "status": status, "monitor": name, "msg": ctx.msg});
        if let Value::Object(o) = &mut data {
            if let Some(h) = &ctx.heartbeat {
                let hb = nu::heartbeat_json(h, ctx);
                o.insert(
                    "heartbeat".into(),
                    json!({"status": hb["status"], "time": hb["time"], "ping": hb["ping"], "msg": hb["msg"], "timezone": hb["timezone"]}),
                );
            }
            if let Some(m) = &ctx.monitor {
                let mj = nu::monitor_json(m);
                o.insert(
                    "monitorInfo".into(),
                    json!({"id": mj["id"], "name": mj["name"], "type": mj["type"], "url": mj["url"], "hostname": mj["hostname"], "port": mj["port"]}),
                );
            }
        }
        let mut req = ctx
            .http
            .post(cfg_str(config, "flowtriqWebhookUrl"))
            .json(&data);
        if let Some(key) = cfg_opt(config, "flowtriqApiKey") {
            req = req.header("X-API-Key", key);
        }
        nu::send(req).await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn test_and_down() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"flowtriqWebhookUrl": format!("{}/api/webhooks/1", m.url), "flowtriqApiKey": "k"}),
        );
        assert_eq!(
            Flowtriq.send(&c, &test_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        Flowtriq.send(&c, &down_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/api/webhooks/1")
        );
        assert_eq!(r[0].header("x-api-key"), "k");
        assert_eq!(
            r[0].json(),
            json!({"source": "uptime-kuma", "status": "info", "monitor": "Unknown", "msg": "Test message"})
        );
        let b = r[1].json();
        assert_eq!(b["status"], "down");
        assert_eq!(b["monitor"], "My Site");
        assert_eq!(b["heartbeat"]["status"], 0);
        assert_eq!(b["heartbeat"]["time"], "2023-11-14 22:13:20.000");
        assert_eq!(b["monitorInfo"]["url"], "https://example.com");
    }
}
