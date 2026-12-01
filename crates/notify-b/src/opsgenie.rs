//! Notification provider `Opsgenie`. Upstream: server/notification-providers/opsgenie.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap, Status};
use kuma_plugin::notify_util::{SENT, cfg_bool, cfg_str, send, status};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::openwa::encode_uri_component;
use crate::util::api;

pub struct Opsgenie;

#[async_trait]
impl Notifier for Opsgenie {
    fn id(&self) -> &'static str {
        "Opsgenie"
    }
    fn name(&self) -> &'static str {
        "Opsgenie"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::select(
                "opsgenieRegion",
                "Region",
                &[("us", "US (Default)"), ("eu", "EU")],
            )
            .required(),
            Field::password("opsgenieApiKey", "API Key").required(),
            Field::number("opsgeniePriority", "Priority"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let priority = if cfg_bool(config, "opsgeniePriority") {
            cfg_str(config, "opsgeniePriority")
        } else {
            "3".into()
        };
        let alerts_url = api(if cfg_str(config, "opsgenieRegion") == "eu" {
            "https://api.eu.opsgenie.com/v2/alerts"
        } else {
            "https://api.opsgenie.com/v2/alerts"
        });
        let name = ctx
            .monitor
            .as_ref()
            .map(|m| m.name.clone())
            .unwrap_or_default();
        let (url, data) = match status(ctx) {
            None => (
                alerts_url,
                json!({"message": ctx.msg, "alias": "uptime-kuma-notification-test", "source": "Uptime Kuma", "priority": "P5"}),
            ),
            Some(Status::Down) => {
                let message = if ctx.monitor.is_some() {
                    format!("Uptime Kuma Alert: {name}")
                } else {
                    "Uptime Kuma Alert".into()
                };
                (
                    alerts_url,
                    json!({"message": message, "alias": name, "description": ctx.msg, "source": "Uptime Kuma",
                        "priority": format!("P{priority}")}),
                )
            }
            Some(Status::Up) => (
                format!(
                    "{alerts_url}/{}/close?identifierType=alias",
                    encode_uri_component(&name)
                ),
                json!({"source": "Uptime Kuma"}),
            ),
            // upstream returns undefined for other statuses
            Some(_) => return Ok(String::new()),
        };
        post(config, ctx, &url, &data).await
    }
}

async fn post(
    config: &JsonMap,
    ctx: &NotifyContext,
    url: &str,
    data: &Value,
) -> anyhow::Result<String> {
    // axios already rejects non-2xx, so upstream's status checks after the call never trigger
    send(
        ctx.http
            .post(url)
            .header(
                "Authorization",
                format!("GenieKey {}", cfg_str(config, "opsgenieApiKey")),
            )
            .json(data),
    )
    .await?;
    Ok(SENT.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    fn conf(region: &str) -> JsonMap {
        cfg(json!({"opsgenieRegion": region, "opsgenieApiKey": "key"}))
    }

    #[tokio::test]
    async fn test_message() {
        let m = mock(202, "{}").await;
        assert_eq!(
            Opsgenie
                .send(&conf("eu"), &ctx_test())
                .await
                .ok()
                .as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/v2/alerts"));
        assert_eq!(r.header("authorization"), "GenieKey key");
        assert_eq!(
            r.json(),
            json!({"message": "Uptime Kuma Testing", "alias": "uptime-kuma-notification-test", "source": "Uptime Kuma", "priority": "P5"})
        );
    }

    #[tokio::test]
    async fn down_then_up() {
        let m = mock(202, "{}").await;
        let mut c = conf("us");
        c.insert("opsgeniePriority".into(), json!(1));
        Opsgenie.send(&c, &ctx_down()).await.ok();
        Opsgenie.send(&c, &ctx_up()).await.ok();
        let r = m.reqs();
        assert_eq!(
            r[0].json(),
            json!({"message": "Uptime Kuma Alert: My Site", "alias": "My Site",
                "description": "[My Site] [🔴 Down] connection refused", "source": "Uptime Kuma", "priority": "P1"})
        );
        assert_eq!(r[1].uri, "/v2/alerts/My%20Site/close?identifierType=alias");
        assert_eq!(r[1].json(), json!({"source": "Uptime Kuma"}));
    }

    #[tokio::test]
    async fn default_priority() {
        let m = mock(202, "{}").await;
        Opsgenie.send(&conf("us"), &ctx_down()).await.ok();
        assert_eq!(m.one().json()["priority"], "P3");
    }
}
