//! Notification provider `FlashDuty`. Upstream: server/notification-providers/flashduty.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap, Monitor, Status};
use kuma_plugin::notify_util::{self as nu, cfg_opt, cfg_str};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::json;

const BASE: &str = "https://api.flashcat.cloud";

pub struct Flashduty;

/// Upstream `genMonitorUrl`.
fn gen_monitor_url(m: &Monitor) -> Option<String> {
    let host = m.hostname.clone();
    match (m.kind.as_str(), m.port) {
        ("port", Some(p)) if p != 0 => Some(format!("{}:{p}", host.unwrap_or_default())),
        _ => host.or_else(|| m.url.clone()),
    }
}

/// `Math.random().toString(36).substring(7)`-like random key.
fn random_key() -> String {
    const CHARS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    (0..5)
        .map(|_| CHARS[rand::random_range(0..CHARS.len())] as char)
        .collect()
}

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let (title, body, monitor, event_status) = match (&ctx.heartbeat, &ctx.monitor) {
        (Some(h), Some(m)) if h.status == Status::Up => (
            "Uptime Kuma Monitor ✅ Up",
            h.msg.clone(),
            m.clone(),
            Some("Ok".to_string()),
        ),
        (Some(h), Some(m)) if h.status == Status::Down => (
            "Uptime Kuma Monitor 🔴 Down",
            h.msg.clone(),
            m.clone(),
            cfg_opt(config, "flashdutySeverity"),
        ),
        (Some(_), _) => return Ok(nu::SENT.into()),
        (None, _) => {
            let m = Monitor {
                kind: "ping".into(),
                url: Some(ctx.msg.clone()),
                name: "https://flashcat.cloud".into(),
                ..Default::default()
            };
            ("Uptime Kuma Alert", ctx.msg.clone(), m, None)
        }
    };
    let body = if body.is_empty() {
        "N/A".to_string()
    } else {
        body
    };
    let mut labels = JsonMap::new();
    // undefined is dropped by JSON.stringify upstream
    if let Some(resource) = gen_monitor_url(&monitor) {
        labels.insert("resource".into(), resource.into());
    }
    labels.insert("check".into(), monitor.name.clone().into());
    for t in &monitor.tags {
        labels.insert(t.name.clone(), t.value.clone().into());
    }
    let key = cfg_str(config, "flashdutyIntegrationKey");
    let url = if key.starts_with("http") {
        key
    } else {
        format!("{base}/event/push/alert/standard?integration_key={key}")
    };
    let data = json!({
        "description": format!("[{title}] [{}] {body}", monitor.name),
        "title": title,
        "event_status": event_status.unwrap_or_else(|| "Info".into()),
        "alert_key": if monitor.id != 0 { monitor.id.to_string() } else { random_key() },
        "labels": labels,
    });
    // upstream sets client/client_url on the axios options, not the body, so they are never sent
    let resp = nu::post_json(&ctx.http, &url, &data).await?;
    Ok(match resp.status().canonical_reason() {
        Some(reason) => format!("FlashDuty notification succeed: {reason}"),
        None => nu::SENT.into(),
    })
}

#[async_trait]
impl Notifier for Flashduty {
    fn id(&self) -> &'static str {
        "FlashDuty"
    }
    fn name(&self) -> &'static str {
        "FlashDuty (快猫星云)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("flashdutyIntegrationKey", "Push URL")
                .required()
                .placeholder("Copy from the alerting integration page"),
            Field::select(
                "flashdutySeverity",
                "Severity",
                &[
                    ("Info", "Info"),
                    ("Warning", "Warning"),
                    ("Critical", "Critical"),
                ],
            )
            .required()
            .default_value("Info"),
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
        let c = cfg(json!({"flashdutyIntegrationKey": "ikey", "flashdutySeverity": "Critical"}));
        let r = send_to(&m.url, &c, &test_ctx()).await;
        assert_eq!(
            r.ok().as_deref(),
            Some("FlashDuty notification succeed: OK")
        );
        send_to(&m.url, &c, &down_ctx()).await.ok();
        send_to(&m.url, &c, &up_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].uri.as_str()),
            ("POST", "/event/push/alert/standard?integration_key=ikey")
        );
        assert_eq!(r[0].header("content-type"), "application/json");
        let b = r[0].json();
        assert_eq!(
            b["description"],
            "[Uptime Kuma Alert] [https://flashcat.cloud] Test message"
        );
        assert_eq!(b["event_status"], "Info");
        assert_eq!(
            b["labels"],
            json!({"resource": "Test message", "check": "https://flashcat.cloud"})
        );
        assert_eq!(b["alert_key"].as_str().map(str::len), Some(5));
        let b = r[1].json();
        assert_eq!(b["title"], "Uptime Kuma Monitor 🔴 Down");
        assert_eq!(
            b["description"],
            "[Uptime Kuma Monitor 🔴 Down] [My Site] beat msg"
        );
        assert_eq!(
            (b["event_status"].as_str(), b["alert_key"].as_str()),
            (Some("Critical"), Some("1"))
        );
        assert_eq!(b["labels"]["resource"], "https://example.com");
        assert_eq!(r[2].json()["event_status"], "Ok");
    }

    #[tokio::test]
    async fn full_push_url() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"flashdutyIntegrationKey": format!("{}/custom?k=1", m.url)}));
        send_to("http://unused.invalid", &c, &test_ctx()).await.ok();
        assert_eq!(m.one().uri, "/custom?k=1");
    }
}
