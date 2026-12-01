//! Notification provider `PagerDuty`. Upstream: server/notification-providers/pagerduty.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap, Status};
use kuma_plugin::notify_util::{cfg_opt, cfg_str, post_json, status};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Pagerduty;

#[async_trait]
impl Notifier for Pagerduty {
    fn id(&self) -> &'static str {
        "PagerDuty"
    }
    fn name(&self) -> &'static str {
        "PagerDuty"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("pagerdutyIntegrationKey", "Integration Key").required(),
            Field::text("pagerdutyIntegrationUrl", "Integration URL")
                .default_value("https://events.pagerduty.com/v2/enqueue"),
            Field::select(
                "pagerdutyPriority",
                "Priority",
                &[
                    ("info", "info"),
                    ("warning", "warning"),
                    ("error", "error"),
                    ("critical", "critical"),
                ],
            )
            .default_value("warning"),
            Field::select(
                "pagerdutyAutoResolve",
                "Auto resolve or acknowledged",
                &[
                    ("0", "do nothing"),
                    ("acknowledge", "auto acknowledged"),
                    ("resolve", "auto resolve"),
                ],
            )
            .default_value("0"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let hb_msg = ctx.heartbeat.as_ref().map(|h| {
            if h.msg.is_empty() {
                "N/A".to_string()
            } else {
                h.msg.clone()
            }
        });
        let (title, body, action) = match status(ctx) {
            None => ("Uptime Kuma Alert", ctx.msg.clone(), "trigger"),
            Some(Status::Up) => (
                "Uptime Kuma Monitor ✅ Up",
                hb_msg.unwrap_or_default(),
                "resolve",
            ),
            Some(Status::Down) => (
                "Uptime Kuma Monitor 🔴 Down",
                hb_msg.unwrap_or_default(),
                "trigger",
            ),
            // upstream returns undefined for other statuses
            Some(_) => return Ok(String::new()),
        };
        // test sends use a fake monitor {type: "ping", url: "Uptime Kuma Test Button"}
        let (source, name, dedup) = match &ctx.monitor {
            None => (
                "Uptime Kuma Test Button".to_string(),
                None,
                "Uptime Kuma/test".to_string(),
            ),
            Some(m) => {
                let host = m.hostname.clone();
                let source = if m.kind == "port" {
                    let mut s = host.unwrap_or_default();
                    if let Some(p) = m.port.filter(|p| *p != 0) {
                        s.push_str(&format!(":{p}"));
                    }
                    s
                } else {
                    host.unwrap_or_else(|| m.url.clone().unwrap_or_default())
                };
                let dedup = if m.id != 0 {
                    format!("Uptime Kuma/{}", m.id)
                } else {
                    "Uptime Kuma/test".into()
                };
                (
                    source,
                    Some(m.name.clone()).filter(|n| !n.is_empty()),
                    dedup,
                )
            }
        };
        let event_action = if action == "resolve" {
            if cfg_str(config, "pagerdutyAutoResolve") == "0" {
                return Ok("no action required".into());
            }
            config.get("pagerdutyAutoResolve").cloned()
        } else {
            Some(json!(action))
        };
        let summary = match name {
            Some(n) => format!("[{title}] [{n}] {body}"),
            None => format!("[{title}] {body}"),
        };
        let mut data = json!({
            "payload": {
                "summary": summary,
                "severity": cfg_opt(config, "pagerdutyPriority").unwrap_or_else(|| "warning".into()),
                "source": source,
            },
            "routing_key": config.get("pagerdutyIntegrationKey"),
            "dedup_key": dedup,
        });
        if let (Some(a), Some(o)) = (event_action, data.as_object_mut()) {
            o.insert("event_action".into(), a);
        }
        // upstream sets `client`/`client_url` on the axios options, not the body, so they are never sent
        let resp = post_json(
            &ctx.http,
            &cfg_str(config, "pagerdutyIntegrationUrl"),
            &data,
        )
        .await?;
        Ok(format!(
            "PagerDuty notification succeed: {}",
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
            json!({"pagerdutyIntegrationKey": "rk", "pagerdutyIntegrationUrl": format!("{url}/v2/enqueue"),
            "pagerdutyAutoResolve": resolve}),
        )
    }

    #[tokio::test]
    async fn test_message() {
        let m = mock(202, r#"{"status":"success"}"#).await;
        let out = Pagerduty.send(&conf(&m.url, "0"), &ctx_test()).await.ok();
        assert_eq!(
            out.as_deref(),
            Some("PagerDuty notification succeed: Accepted")
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/v2/enqueue"));
        assert_eq!(
            r.json(),
            json!({"payload": {"summary": "[Uptime Kuma Alert] Uptime Kuma Testing", "severity": "warning",
                "source": "Uptime Kuma Test Button"}, "routing_key": "rk", "dedup_key": "Uptime Kuma/test",
                "event_action": "trigger"})
        );
    }

    #[tokio::test]
    async fn down_and_up() {
        let m = mock(202, "{}").await;
        let c = conf(&m.url, "resolve");
        Pagerduty.send(&c, &ctx_down()).await.ok();
        Pagerduty.send(&c, &ctx_up()).await.ok();
        let r = m.reqs();
        assert_eq!(
            r[0].json()["payload"]["summary"],
            "[Uptime Kuma Monitor 🔴 Down] [My Site] connection refused"
        );
        assert_eq!(r[0].json()["payload"]["source"], "https://example.com");
        assert_eq!(r[0].json()["dedup_key"], "Uptime Kuma/7");
        assert_eq!(r[1].json()["event_action"], "resolve");
    }

    #[tokio::test]
    async fn up_do_nothing() {
        let m = mock(202, "{}").await;
        let out = Pagerduty.send(&conf(&m.url, "0"), &ctx_up()).await.ok();
        assert_eq!(out.as_deref(), Some("no action required"));
        assert!(m.reqs().is_empty());
    }
}
