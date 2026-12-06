//! Notification provider `signalgrid`. Upstream: server/notification-providers/signalgrid.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_str, json_body, send, status};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::Value;

use crate::util::api;

pub struct Signalgrid;

#[async_trait]
impl Notifier for Signalgrid {
    fn id(&self) -> &'static str {
        "signalgrid"
    }
    fn name(&self) -> &'static str {
        "Signalgrid"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("signalgridClientKey", "Client Key").required(),
            Field::text("signalgridChannel", "Channel").required(),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let name = ctx
            .monitor
            .as_ref()
            .map(|m| m.name.as_str())
            .unwrap_or_default();
        let (kind, title) = match status(ctx) {
            Some(Status::Down) => ("CRIT", format!("{name} Down")),
            Some(Status::Up) => ("SUCCESS", format!("{name} Up")),
            _ => ("INFO", "ruptime".to_string()),
        };
        let form = [
            ("client_key", cfg_str(config, "signalgridClientKey")),
            ("channel", cfg_str(config, "signalgridChannel")),
            ("title", title),
            ("body", ctx.msg.clone()),
            ("type", kind.into()),
            ("critical", "false".into()),
        ];
        let resp = send(
            ctx.http
                .post(api("https://api.signalgrid.co/v1/push"))
                .form(&form),
        )
        .await?;
        let data = json_body(resp).await?;
        let code = match data.get("code") {
            None | Some(Value::Null | Value::Bool(false)) => None,
            Some(Value::String(s)) if s.is_empty() => None,
            Some(Value::Number(n)) if n.as_f64() == Some(0.0) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(v) => Some(v.to_string()),
        };
        if code.is_some_and(|c| c != "200") {
            let text = data
                .get("text")
                .and_then(Value::as_str)
                .filter(|t| !t.is_empty());
            anyhow::bail!("{}", text.unwrap_or("Signalgrid API request failed"));
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use serde_json::json;

    #[tokio::test]
    async fn down_form() {
        let m = mock(200, r#"{"code":200}"#).await;
        let c = cfg(json!({"signalgridClientKey": "ck", "signalgridChannel": "ch"}));
        assert_eq!(
            Signalgrid.send(&c, &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/v1/push"));
        assert_eq!(
            r.header("content-type"),
            "application/x-www-form-urlencoded"
        );
        let f: Vec<(String, String)> = r.form();
        let get = |k: &str| {
            f.iter()
                .find(|(a, _)| a == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        assert_eq!(get("client_key"), "ck");
        assert_eq!(get("title"), "My Site Down");
        assert_eq!(get("type"), "CRIT");
        assert_eq!(get("critical"), "false");
        assert_eq!(get("body"), "[My Site] [🔴 Down] connection refused");
    }

    #[tokio::test]
    async fn test_and_api_error() {
        let m = mock(200, r#"{"code":"401","text":"invalid key"}"#).await;
        let e = Signalgrid
            .send(&cfg(json!({})), &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("invalid key"));
        let f = m.one().form();
        assert!(f.contains(&("type".into(), "INFO".into())));
        assert!(f.contains(&("title".into(), "ruptime".into())));
    }
}
