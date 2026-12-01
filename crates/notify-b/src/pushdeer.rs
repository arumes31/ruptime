//! Notification provider `PushDeer`. Upstream: server/notification-providers/pushdeer.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap, Status};
use kuma_plugin::notify_util::{SENT, cfg_opt, json_body, post_json, status};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::openwa::trim_trailing_slashes;
use crate::util::api;

pub struct Pushdeer;

#[async_trait]
impl Notifier for Pushdeer {
    fn id(&self) -> &'static str {
        "PushDeer"
    }
    fn name(&self) -> &'static str {
        "PushDeer"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("pushdeerServer", "PushDeer Server URL")
                .placeholder("https://api2.pushdeer.com")
                .help("Leave blank to use the official server"),
            Field::password("pushdeerKey", "PushDeer Key")
                .required()
                .placeholder("PDUxxxx"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let server =
            cfg_opt(config, "pushdeerServer").unwrap_or_else(|| api("https://api2.pushdeer.com"));
        let url = format!("{}/message/push", trim_trailing_slashes(server.trim()));
        let name = ctx
            .monitor
            .as_ref()
            .map(|m| m.name.as_str())
            .unwrap_or_default();
        let valid = ctx.monitor.is_some();
        let title = match status(ctx) {
            Some(Status::Up) if valid => format!("## Uptime Kuma: {name} up"),
            Some(Status::Down) if valid => format!("## Uptime Kuma: {name} down"),
            _ => "## Uptime Kuma Message".into(),
        };
        let mut data = JsonMap::new();
        if let Some(k) = config.get("pushdeerKey") {
            data.insert("pushkey".into(), k.clone());
        }
        data.insert("text".into(), json!(title));
        data.insert("desp".into(), json!(ctx.msg.replace('\n', "\n\n")));
        data.insert("type".into(), json!("markdown"));
        let res = json_body(post_json(&ctx.http, &url, &Value::Object(data)).await?).await?;
        if let Some(err) = res.get("error") {
            anyhow::bail!(match err {
                Value::String(s) => s.clone(),
                v => v.to_string(),
            });
        }
        // shortcut: upstream throws a TypeError when `content.result` is missing; we report it as an invalid key
        let result = res
            .pointer("/content/result")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let Some(first) = result.first() else {
            anyhow::bail!("Invalid PushDeer key")
        };
        let parsed: Value = first
            .as_str()
            .and_then(|s| serde_json::from_str(s).ok())
            .unwrap_or(Value::Null);
        if parsed.get("success").and_then(Value::as_str) != Some("ok") {
            anyhow::bail!("Unknown error");
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    const OK: &str =
        r#"{"code":0,"content":{"result":["{\"counts\":1,\"logs\":[],\"success\":\"ok\"}"]}}"#;

    #[tokio::test]
    async fn down_custom_server() {
        let m = mock(200, OK).await;
        let c = cfg(json!({"pushdeerServer": format!(" {}/ ", m.url), "pushdeerKey": "PDU1"}));
        assert_eq!(
            Pushdeer.send(&c, &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/message/push"));
        assert_eq!(
            r.json(),
            json!({"pushkey": "PDU1", "text": "## Uptime Kuma: My Site down",
                "desp": "[My Site] [🔴 Down] connection refused", "type": "markdown"})
        );
    }

    #[tokio::test]
    async fn test_message_default_server() {
        let m = mock(200, OK).await;
        let c = cfg(json!({"pushdeerKey": "PDU1"}));
        Pushdeer.send(&c, &ctx_test()).await.ok();
        assert_eq!(m.one().json()["text"], "## Uptime Kuma Message");
    }

    #[tokio::test]
    async fn errors() {
        let c = cfg(json!({"pushdeerKey": "PDU1"}));
        let _m = mock(200, r#"{"content":{"result":[]}}"#).await;
        let e = Pushdeer
            .send(&c, &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("Invalid PushDeer key"));
        let _m = mock(200, r#"{"error":"bad key"}"#).await;
        let e = Pushdeer
            .send(&c, &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("bad key"));
        let _m = mock(200, r#"{"content":{"result":["{\"success\":\"no\"}"]}}"#).await;
        let e = Pushdeer
            .send(&c, &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("Unknown error"));
    }
}
