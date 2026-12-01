//! Notification provider `Splunk`. Upstream: server/notification-providers/splunk.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap, Status};
use kuma_plugin::notify_util::{cfg_str, send, status};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::copy_keys;

pub struct Splunk;

struct Target {
    address: String,
    name: String,
    id: String,
}

async fn post(
    config: &JsonMap,
    ctx: &NotifyContext,
    title: &str,
    body: &str,
    target: Target,
    recovery: bool,
) -> anyhow::Result<String> {
    let action_key = if recovery {
        if cfg_str(config, "splunkAutoResolve") == "0" {
            return Ok("No action required".into());
        }
        "splunkAutoResolve"
    } else {
        "splunkSeverity"
    };
    let mut data = JsonMap::new();
    copy_keys(&mut data, config, &[("message_type", action_key)]);
    data.insert(
        "state_message".into(),
        json!(format!("[{title}] [{}] {body}", target.address)),
    );
    data.insert(
        "entity_display_name".into(),
        json!(format!("Uptime Kuma Alert: {}", target.name)),
    );
    copy_keys(
        &mut data,
        config,
        &[("routing_key", "pagerdutyIntegrationKey")],
    );
    data.insert(
        "entity_id".into(),
        json!(format!("Uptime Kuma/{}", target.id)),
    );
    // upstream also sets `client`/`client_url` on the axios options (not the body), which axios ignores
    let resp = send(
        ctx.http
            .post(cfg_str(config, "splunkRestURL"))
            .json(&Value::Object(data)),
    )
    .await?;
    Ok(match resp.status().canonical_reason() {
        Some(reason) => format!("Splunk notification succeed: {reason}"),
        None => kuma_plugin::notify_util::SENT.into(),
    })
}

#[async_trait]
impl Notifier for Splunk {
    fn id(&self) -> &'static str {
        "Splunk"
    }
    fn name(&self) -> &'static str {
        "Splunk"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("splunkRestURL", "Splunk Rest URL").required(),
            Field::select(
                "splunkSeverity",
                "Severity",
                &[
                    ("INFO", "info"),
                    ("WARNING", "warning"),
                    ("CRITICAL", "critical"),
                ],
            ),
            Field::select(
                "splunkAutoResolve",
                "Auto resolve or acknowledged",
                &[
                    ("0", "do nothing"),
                    ("ACKNOWLEDGEMENT", "auto acknowledged"),
                    ("RECOVERY", "auto resolve"),
                ],
            ),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let (Some(hb), Some(m)) = (&ctx.heartbeat, &ctx.monitor) else {
            let target = Target {
                address: "Uptime Kuma Test Button".into(),
                name: "undefined".into(),
                id: "undefined".into(),
            };
            return post(config, ctx, "Uptime Kuma Alert", &ctx.msg, target, false).await;
        };
        let host = m.hostname.clone();
        let address = match (m.kind.as_str(), host) {
            ("port", h) => {
                let h = h.unwrap_or_else(|| "null".into());
                match m.port {
                    Some(p) if p != 0 => format!("{h}:{p}"),
                    _ => h,
                }
            }
            (_, Some(h)) => h,
            (_, None) => m.url.clone().unwrap_or_default(),
        };
        let target = Target {
            address,
            name: m.name.clone(),
            id: m.id.to_string(),
        };
        let msg = if hb.msg.is_empty() {
            "N/A"
        } else {
            hb.msg.as_str()
        };
        match status(ctx) {
            Some(Status::Up) => {
                post(config, ctx, "Uptime Kuma Monitor ✅ Up", msg, target, true).await
            }
            Some(Status::Down) => {
                post(
                    config,
                    ctx,
                    "Uptime Kuma Monitor 🔴 Down",
                    msg,
                    target,
                    false,
                )
                .await
            }
            // upstream returns undefined for other statuses
            _ => Ok(String::new()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    fn conf(url: &str) -> JsonMap {
        cfg(
            json!({"splunkRestURL": format!("{url}/rest"), "splunkSeverity": "CRITICAL", "splunkAutoResolve": "RECOVERY"}),
        )
    }

    #[tokio::test]
    async fn test_message() {
        let m = mock(200, "{}").await;
        assert_eq!(
            Splunk
                .send(&conf(&m.url), &ctx_test())
                .await
                .ok()
                .as_deref(),
            Some("Splunk notification succeed: OK")
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/rest"));
        assert_eq!(
            r.json(),
            json!({"message_type": "CRITICAL",
                "state_message": "[Uptime Kuma Alert] [Uptime Kuma Test Button] Uptime Kuma Testing",
                "entity_display_name": "Uptime Kuma Alert: undefined", "entity_id": "Uptime Kuma/undefined"})
        );
    }

    #[tokio::test]
    async fn down_and_up() {
        let m = mock(200, "{}").await;
        Splunk.send(&conf(&m.url), &ctx_down()).await.ok();
        Splunk.send(&conf(&m.url), &ctx_up()).await.ok();
        let r = m.reqs();
        assert_eq!(
            r[0].json(),
            json!({"message_type": "CRITICAL",
                "state_message": "[Uptime Kuma Monitor 🔴 Down] [https://example.com] connection refused",
                "entity_display_name": "Uptime Kuma Alert: My Site", "entity_id": "Uptime Kuma/7"})
        );
        assert_eq!(r[1].json()["message_type"], "RECOVERY");
    }

    #[tokio::test]
    async fn up_do_nothing() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"splunkRestURL": format!("{}/rest", m.url), "splunkAutoResolve": "0"}));
        assert_eq!(
            Splunk.send(&c, &ctx_up()).await.ok().as_deref(),
            Some("No action required")
        );
        assert!(m.reqs().is_empty());
    }
}
