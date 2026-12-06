//! Notification provider `HaloPSA`. Upstream: server/notification-providers/HaloPSA.js
use base64::Engine as _;
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct HaloPSA;

#[async_trait]
impl Notifier for HaloPSA {
    fn id(&self) -> &'static str {
        "HaloPSA"
    }
    fn name(&self) -> &'static str {
        "Halo PSA"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("halowebhookurl", "Halo PSA Webhook URL")
                .required()
                .placeholder("https://your-instance.halopsa.com/api/v1/webhook")
                .help("Enter the webhook URL from your Halo PSA Integration Runbook (Configuration > Integrations > Custom Integrations > Integration Runbooks). Select 'Can only be started from Halo and from a public endpoint' when creating the webhook."),
            Field::text("haloUsername", "Username").placeholder("Username"),
            Field::text("haloPassword", "Password").placeholder("Password"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let status = match nu::status(ctx) {
            Some(Status::Up) => "UP",
            Some(Status::Down) => "DOWN",
            Some(_) if ctx.monitor.is_none() => "NOTIFICATION",
            _ => "UNKNOWN",
        };
        let m = ctx.monitor.as_ref();
        let payload = json!({
            "title": "ruptime Alert",
            "status": status,
            "monitor": m.map(|m| m.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "No Monitor".into()),
            "monitor_id": m.map(|m| m.id).filter(|id| *id != 0).map_or(Value::Null, Value::from),
            "message": ctx.msg,
            "timestamp": chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            "uptime_kuma_version": env!("CARGO_PKG_VERSION"),
        });
        let mut req = ctx
            .http
            .post(cfg_str(config, "halowebhookurl"))
            .json(&payload);
        if let (Some(u), Some(p)) = (
            cfg_opt(config, "haloUsername"),
            cfg_opt(config, "haloPassword"),
        ) {
            let b64 = base64::engine::general_purpose::STANDARD.encode(format!("{u}:{p}"));
            req = req.header("Authorization", format!("Basic {b64}"));
        }
        let resp = nu::send(req).await?;
        let code = resp.status().as_u16();
        if matches!(code, 200 | 201 | 204) {
            return Ok("Sent successfully.".into());
        }
        anyhow::bail!("Received unexpected status code {code} from notification provider HaloPSA")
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
            json!({"halowebhookurl": format!("{}/api/v1/webhook", m.url), "haloUsername": "u", "haloPassword": "p"}),
        );
        for ctx in [test_ctx(), down_ctx(), up_ctx()] {
            assert_eq!(
                HaloPSA.send(&c, &ctx).await.ok().as_deref(),
                Some("Sent successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/api/v1/webhook")
        );
        assert_eq!(r[0].header("authorization"), "Basic dTpw");
        let b = r[0].json();
        assert_eq!(
            (
                b["status"].as_str(),
                b["monitor"].as_str(),
                &b["monitor_id"]
            ),
            (Some("UNKNOWN"), Some("No Monitor"), &Value::Null)
        );
        assert_eq!(b["message"], "Test message");
        assert_eq!(
            (
                r[1].json()["status"].as_str(),
                r[1].json()["monitor_id"].as_i64()
            ),
            (Some("DOWN"), Some(1))
        );
        assert_eq!(r[2].json()["status"], "UP");
    }

    #[tokio::test]
    async fn unexpected_status() {
        let m = mock(202, "").await;
        let c = cfg(json!({"halowebhookurl": m.url}));
        let e = HaloPSA
            .send(&c, &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some("Received unexpected status code 202 from notification provider HaloPSA")
        );
        assert_eq!(m.one().header("authorization"), "");
    }
}
