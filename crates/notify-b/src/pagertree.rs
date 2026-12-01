//! Notification provider `PagerTree`. Upstream: server/notification-providers/pagertree.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{
    cfg_str, ctx_heartbeat_json, ctx_monitor_json, post_json, status,
};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::copy_keys;

pub struct Pagertree;

#[async_trait]
impl Notifier for Pagertree {
    fn id(&self) -> &'static str {
        "PagerTree"
    }
    fn name(&self) -> &'static str {
        "PagerTree"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("pagertreeIntegrationUrl", "Integration URL"),
            Field::select(
                "pagertreeUrgency",
                "Urgency",
                &[
                    ("silent", "Silent"),
                    ("low", "Low"),
                    ("medium", "Medium"),
                    ("high", "High"),
                    ("critical", "Critical"),
                ],
            )
            .default_value("medium"),
            Field::select(
                "pagertreeAutoResolve",
                "Auto Resolve",
                &[("resolve", "Auto Resolve"), ("0", "Do Nothing")],
            )
            .default_value("resolve"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let (event, title) = match status(ctx) {
            None => ("create", Value::String(ctx.msg.clone())),
            Some(Status::Up) if cfg_str(config, "pagertreeAutoResolve") == "resolve" => {
                ("resolve", Value::Null)
            }
            Some(Status::Down) => {
                let name = ctx
                    .monitor
                    .as_ref()
                    .map(|m| m.name.as_str())
                    .unwrap_or_default();
                (
                    "create",
                    json!(format!("ruptime Monitor \"{name}\" is DOWN")),
                )
            }
            // upstream returns undefined otherwise
            _ => return Ok(String::new()),
        };
        let id = match ctx.heartbeat.as_ref().map(|h| h.monitor_id) {
            Some(id) if id != 0 => json!(id),
            _ => json!("ruptime"),
        };
        let mut data = JsonMap::new();
        data.insert("event_type".into(), json!(event));
        data.insert("id".into(), id);
        data.insert("title".into(), title);
        copy_keys(&mut data, config, &[("urgency", "pagertreeUrgency")]);
        data.insert("heartbeat".into(), ctx_heartbeat_json(ctx));
        data.insert("monitor".into(), ctx_monitor_json(ctx));
        // upstream sets `client`/`client_url` on the axios options, not the body, so they are never sent
        let resp = post_json(
            &ctx.http,
            &cfg_str(config, "pagertreeIntegrationUrl"),
            &Value::Object(data),
        )
        .await?;
        Ok(format!(
            "PagerTree notification succeed: {}",
            resp.status().canonical_reason().unwrap_or_default()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    fn conf(url: &str, resolve: &str) -> JsonMap {
        cfg(
            json!({"pagertreeIntegrationUrl": format!("{url}/int"), "pagertreeUrgency": "high", "pagertreeAutoResolve": resolve}),
        )
    }

    #[tokio::test]
    async fn test_message() {
        let m = mock(200, "{}").await;
        let out = Pagertree
            .send(&conf(&m.url, "resolve"), &ctx_test())
            .await
            .ok();
        assert_eq!(out.as_deref(), Some("PagerTree notification succeed: OK"));
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/int"));
        assert_eq!(
            r.json(),
            json!({"event_type": "create", "id": "ruptime", "title": "ruptime Testing", "urgency": "high",
                "heartbeat": null, "monitor": null})
        );
    }

    #[tokio::test]
    async fn down_and_up() {
        let m = mock(200, "{}").await;
        let c = conf(&m.url, "resolve");
        Pagertree.send(&c, &ctx_down()).await.ok();
        Pagertree.send(&c, &ctx_up()).await.ok();
        let r = m.reqs();
        let (d, u) = (r[0].json(), r[1].json());
        assert_eq!(d["title"], "ruptime Monitor \"My Site\" is DOWN");
        assert_eq!(d["id"], 7);
        assert_eq!(d["monitor"]["name"], "My Site");
        assert_eq!(
            (u["event_type"].as_str(), u["title"].is_null()),
            (Some("resolve"), true)
        );
    }

    #[tokio::test]
    async fn up_without_resolve_sends_nothing() {
        let m = mock(200, "{}").await;
        assert_eq!(
            Pagertree
                .send(&conf(&m.url, "0"), &ctx_up())
                .await
                .ok()
                .as_deref(),
            Some("")
        );
        assert!(m.reqs().is_empty());
    }
}
