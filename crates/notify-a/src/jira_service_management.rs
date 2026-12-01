//! Notification provider `JiraServiceManagement`. Upstream: server/notification-providers/jira-service-management.js
use base64::Engine as _;
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap, Status};
use kuma_plugin::notify_util::{self as nu, cfg_opt, cfg_str};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

const BASE: &str = "https://api.atlassian.com";

pub struct JiraServiceManagement;

fn auth(config: &JsonMap) -> String {
    let token = format!(
        "{}:{}",
        cfg_str(config, "jsmEmail"),
        cfg_str(config, "jsmApiToken")
    );
    format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(token)
    )
}

async fn post(
    http: &reqwest::Client,
    config: &JsonMap,
    url: &str,
    data: &Value,
) -> anyhow::Result<String> {
    let req = http
        .post(url)
        .header("Accept", "application/json")
        .header("Authorization", auth(config))
        .json(data);
    nu::send(req).await?;
    Ok(nu::SENT.into())
}

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let priority = cfg_opt(config, "jsmPriority")
        .filter(|p| p != "0")
        .unwrap_or_else(|| "3".into());
    let base_url = format!("{base}/jsm/ops/api/{}/v1", cfg_str(config, "jsmCloudId"));
    let name = ctx
        .monitor
        .as_ref()
        .map(|m| m.name.clone())
        .unwrap_or_default();
    match nu::status(ctx) {
        None => {
            let data = json!({"message": ctx.msg, "alias": "uptime-kuma-notification-test", "source": "Uptime Kuma",
                "priority": "P5", "tags": ["Uptime Kuma"]});
            post(&ctx.http, config, &format!("{base_url}/alerts"), &data).await
        }
        Some(Status::Down) => {
            let message = if ctx.monitor.is_some() {
                format!("Uptime Kuma Alert: {name}")
            } else {
                "Uptime Kuma Alert".into()
            };
            let data = json!({"message": message, "alias": name, "description": ctx.msg, "source": "Uptime Kuma",
                "priority": format!("P{priority}"), "tags": ["Uptime Kuma"]});
            post(&ctx.http, config, &format!("{base_url}/alerts"), &data).await
        }
        Some(Status::Up) => {
            // JSM requires getting the alert ID first, then closing by ID
            let get_url = format!(
                "{base_url}/alerts/alias?alias={}",
                nu::encode_uri_component(&name)
            );
            let resp = nu::send(
                ctx.http
                    .get(get_url)
                    .header("Accept", "application/json")
                    .header("Authorization", auth(config)),
            )
            .await?;
            let data = nu::json_body(resp).await?;
            // JS template literal stringifies a missing id as "undefined"
            let id = match &data["id"] {
                Value::String(s) => s.clone(),
                Value::Null => "undefined".into(),
                v => v.to_string(),
            };
            post(
                &ctx.http,
                config,
                &format!("{base_url}/alerts/{id}/close"),
                &json!({"source": "Uptime Kuma"}),
            )
            .await
        }
        // upstream returns undefined (no request) for other statuses
        Some(_) => Ok(String::new()),
    }
}

#[async_trait]
impl Notifier for JiraServiceManagement {
    fn id(&self) -> &'static str {
        "JiraServiceManagement"
    }
    fn name(&self) -> &'static str {
        "Jira Service Management"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("jsmCloudId", "Cloud ID").required(),
            Field::email("jsmEmail", "Email").required(),
            Field::password("jsmApiToken", "API Token").required(),
            Field::number("jsmPriority", "Priority"),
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

    fn config() -> JsonMap {
        cfg(json!({"jsmCloudId": "cid", "jsmEmail": "a@b.c", "jsmApiToken": "t", "jsmPriority": 2}))
    }

    #[tokio::test]
    async fn test_and_down() {
        let m = mock(202, r#"{"result":"Request will be processed"}"#).await;
        for ctx in [test_ctx(), down_ctx()] {
            assert_eq!(
                send_to(&m.url, &config(), &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/jsm/ops/api/cid/v1/alerts")
        );
        assert_eq!(r[0].header("authorization"), "Basic YUBiLmM6dA==");
        assert_eq!(r[0].json()["priority"], "P5");
        assert_eq!(r[0].json()["alias"], "uptime-kuma-notification-test");
        assert_eq!(
            r[1].json(),
            json!({"message": "Uptime Kuma Alert: My Site", "alias": "My Site", "description": "[My Site] [🔴 Down] beat msg",
                "source": "Uptime Kuma", "priority": "P2", "tags": ["Uptime Kuma"]})
        );
    }

    #[tokio::test]
    async fn up_closes_alert_by_id() {
        let m = mock(200, r#"{"id":"abc"}"#).await;
        assert_eq!(
            send_to(&m.url, &config(), &up_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].uri.as_str()),
            ("GET", "/jsm/ops/api/cid/v1/alerts/alias?alias=My%20Site")
        );
        assert_eq!(
            (r[1].method.as_str(), r[1].path()),
            ("POST", "/jsm/ops/api/cid/v1/alerts/abc/close")
        );
        assert_eq!(r[1].json(), json!({"source": "Uptime Kuma"}));
    }
}
