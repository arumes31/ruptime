//! Notification provider `SIGNL4`. Upstream: server/notification-providers/signl4.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap, Status};
use kuma_plugin::notify_util::{
    SENT, cfg_str, ctx_heartbeat_json, ctx_monitor_json, extract_address, post_json, status,
};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Signl4;

#[async_trait]
impl Notifier for Signl4 {
    fn id(&self) -> &'static str {
        "SIGNL4"
    }
    fn name(&self) -> &'static str {
        "SIGNL4"
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::url("webhookURL", "SIGNL4 Webhook URL").required()]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let mut data = json!({
            "heartbeat": ctx_heartbeat_json(ctx),
            "monitor": ctx_monitor_json(ctx),
            "msg": ctx.msg,
            "X-S4-SourceSystem": "UptimeKuma",
            "monitorUrl": extract_address(ctx.monitor.as_ref()),
        });
        let id = ctx.monitor.as_ref().map(|m| m.id).unwrap_or_default();
        let (title, s4_status) = match (ctx.heartbeat.is_some(), status(ctx)) {
            (false, _) => {
                data["title"] = json!("Uptime Kuma Alert");
                data["message"] = json!(ctx.msg);
                (None, None)
            }
            (true, Some(Status::Up)) => (Some("Uptime Kuma Monitor ✅ Up"), Some("resolved")),
            (true, Some(Status::Down)) => (Some("Uptime Kuma Monitor 🔴 Down"), Some("new")),
            _ => (None, None),
        };
        if let (Some(t), Some(s)) = (title, s4_status) {
            data["title"] = json!(t);
            // SIGNL4 resolves the alerts whose external ID matches, so the ID differs per monitor
            data["X-S4-ExternalID"] = json!(format!("UptimeKuma-{id}"));
            data["X-S4-Status"] = Value::from(s);
        }
        post_json(&ctx.http, &cfg_str(config, "webhookURL"), &data).await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    fn ctx_for(id: i64, s: Status) -> NotifyContext {
        let mut c = ctx_status(s);
        if let Some(m) = c.monitor.as_mut() {
            m.id = id;
            m.name = format!("Monitor {id}");
        }
        c
    }

    // Port of upstream test-signl4.js
    #[tokio::test]
    async fn uses_monitor_id_as_external_id() {
        let m = mock(200, "").await;
        let c = cfg(json!({"webhookURL": format!("{}/webhook/team-secret", m.url)}));
        Signl4.send(&c, &ctx_for(7, Status::Down)).await.ok();
        Signl4.send(&c, &ctx_for(8, Status::Down)).await.ok();
        Signl4.send(&c, &ctx_for(7, Status::Up)).await.ok();
        let got: Vec<(Value, Value)> = m
            .reqs()
            .iter()
            .map(|r| {
                (
                    r.json()["X-S4-ExternalID"].clone(),
                    r.json()["X-S4-Status"].clone(),
                )
            })
            .collect();
        assert_eq!(
            got,
            vec![
                (json!("UptimeKuma-7"), json!("new")),
                (json!("UptimeKuma-8"), json!("new")),
                (json!("UptimeKuma-7"), json!("resolved")),
            ]
        );
    }

    #[tokio::test]
    async fn test_message() {
        let m = mock(200, "").await;
        let c = cfg(json!({"webhookURL": format!("{}/webhook/x", m.url)}));
        assert_eq!(
            Signl4.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/webhook/x"));
        assert_eq!(
            r.json(),
            json!({"heartbeat": null, "monitor": null, "msg": "Uptime Kuma Testing", "X-S4-SourceSystem": "UptimeKuma",
                "monitorUrl": "", "title": "Uptime Kuma Alert", "message": "Uptime Kuma Testing"})
        );
    }
}
