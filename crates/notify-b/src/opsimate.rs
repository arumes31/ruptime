//! Notification provider `OpsiMate`. Upstream: server/notification-providers/opsimate.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_str, ctx_heartbeat_json, ctx_monitor_json, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Opsimate;

#[async_trait]
impl Notifier for Opsimate {
    fn id(&self) -> &'static str {
        "OpsiMate"
    }
    fn name(&self) -> &'static str {
        "OpsiMate"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::url("opsimateURL", "OpsiMate URL")
                .required()
                .default_value("")
                .placeholder("https://opsimate.example.com:3001")
                .help("The base URL of the OpsiMate API (the server port, not the web UI)."),
            Field::password("opsimateAPIToken", "API Token")
                .required()
                .help("The value of the API_TOKEN setting of your OpsiMate server (default: opsimate)."),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let base = cfg_str(config, "opsimateURL");
        let base = base.strip_suffix('/').unwrap_or(&base);
        let data = json!({"heartbeat": ctx_heartbeat_json(ctx), "monitor": ctx_monitor_json(ctx), "msg": ctx.msg});
        send(
            ctx.http
                .post(format!("{base}/api/v1/alerts/custom/uptimekuma"))
                .header("x-api-token", cfg_str(config, "opsimateAPIToken"))
                .json(&data),
        )
        .await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn down() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"opsimateURL": format!("{}/", m.url), "opsimateAPIToken": "tok"}));
        assert_eq!(
            Opsimate.send(&c, &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!(
            (r.method.as_str(), r.path()),
            ("POST", "/api/v1/alerts/custom/uptimekuma")
        );
        assert_eq!(r.header("x-api-token"), "tok");
        assert_eq!(r.header("content-type"), "application/json");
        let j = r.json();
        assert_eq!(j["msg"], "[My Site] [🔴 Down] connection refused");
        assert_eq!(j["heartbeat"]["status"], 0);
        assert_eq!(j["monitor"]["name"], "My Site");
    }

    #[tokio::test]
    async fn test_message() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"opsimateURL": m.url, "opsimateAPIToken": "tok"}));
        Opsimate.send(&c, &ctx_test()).await.ok();
        assert_eq!(
            m.one().json(),
            json!({"heartbeat": null, "monitor": null, "msg": "ruptime Testing"})
        );
    }
}
