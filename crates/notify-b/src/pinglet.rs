//! Notification provider `pinglet`. Upstream: server/notification-providers/pinglet.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_str, ctx_heartbeat_json, ctx_monitor_json, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Pinglet;

#[async_trait]
impl Notifier for Pinglet {
    fn id(&self) -> &'static str {
        "pinglet"
    }
    fn name(&self) -> &'static str {
        "Pinglet"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::url("pingletPublishUrl", "Topic URL")
                .required()
                .placeholder("https://app.pinglet.co.uk/your-namespace/alerts")
                .help("The publish URL of the Pinglet topic to send alerts to, e.g. https://app.pinglet.co.uk/your-namespace/alerts. The topic is created on first publish if it doesn't exist yet."),
            Field::password("pingletApiKey", "API Key").required(),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let url = cfg_str(config, "pingletPublishUrl");
        let url = url.strip_suffix('/').unwrap_or(&url);
        // Pinglet's uptimekuma rewriter maps the raw webhook payload server-side
        let data = json!({"heartbeat": ctx_heartbeat_json(ctx), "monitor": ctx_monitor_json(ctx), "msg": ctx.msg});
        send(
            ctx.http
                .post(url)
                .header(
                    "Authorization",
                    format!("Bearer {}", cfg_str(config, "pingletApiKey")),
                )
                .query(&[("rewrite", "uptimekuma")])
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
        let c = cfg(
            json!({"pingletPublishUrl": format!("{}/ns/alerts/", m.url), "pingletApiKey": "k"}),
        );
        assert_eq!(
            Pinglet.send(&c, &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!(
            (r.method.as_str(), r.uri.as_str()),
            ("POST", "/ns/alerts?rewrite=uptimekuma")
        );
        assert_eq!(r.header("authorization"), "Bearer k");
        assert_eq!(r.json()["heartbeat"]["status"], 0);
        assert_eq!(r.json()["monitor"]["name"], "My Site");
    }

    #[tokio::test]
    async fn test_message() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"pingletPublishUrl": format!("{}/t", m.url), "pingletApiKey": "k"}));
        Pinglet.send(&c, &ctx_test()).await.ok();
        assert_eq!(
            m.one().json(),
            json!({"heartbeat": null, "monitor": null, "msg": "ruptime Testing"})
        );
    }
}
