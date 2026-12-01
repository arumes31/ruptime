//! Notification provider `WPush`. Upstream: server/notification-providers/wpush.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap, Status};
use kuma_plugin::notify_util::{SENT, json_body, post_json, status};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::{api, copy_keys};

pub struct Wpush;

/// Upstream `checkStatus` (shared shape with WxPusher).
pub(crate) fn status_title(ctx: &NotifyContext) -> String {
    let name = ctx
        .monitor
        .as_ref()
        .map(|m| m.name.as_str())
        .unwrap_or("undefined");
    match status(ctx) {
        Some(Status::Up) => format!("UptimeKuma Monitor Up {name}"),
        Some(Status::Down) => format!("UptimeKuma Monitor Down {name}"),
        _ => "UptimeKuma Message".into(),
    }
}

/// A thrown JS value as upstream's `String(error)` shows it.
pub(crate) fn js_string(v: Option<&Value>) -> String {
    match v {
        Some(Value::String(s)) => s.clone(),
        None => "undefined".into(),
        Some(v) => v.to_string(),
    }
}

#[async_trait]
impl Notifier for Wpush {
    fn id(&self) -> &'static str {
        "WPush"
    }
    fn name(&self) -> &'static str {
        "WPush(wpush.cn)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("wpushAPIkey", "WPush API Key")
                .required()
                .placeholder("WPushxxxxx"),
            Field::select(
                "wpushChannel",
                "发送通道",
                &[
                    ("wechat", "微信"),
                    ("sms", "短信"),
                    ("mail", "邮件"),
                    ("feishu", "飞书"),
                    ("dingtalk", "钉钉"),
                    ("wechat_work", "企业微信"),
                ],
            )
            .required(),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let mut data = JsonMap::new();
        data.insert("title".into(), json!(status_title(ctx)));
        data.insert("content".into(), json!(ctx.msg));
        copy_keys(
            &mut data,
            config,
            &[("apikey", "wpushAPIkey"), ("channel", "wpushChannel")],
        );
        let resp = post_json(
            &ctx.http,
            &api("https://api.wpush.cn/api/v1/send"),
            &Value::Object(data),
        )
        .await?;
        let body = json_body(resp).await?;
        if body.get("code") != Some(&json!(0)) {
            anyhow::bail!(js_string(body.get("message")));
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn down_message() {
        let m = mock(200, r#"{"code":0}"#).await;
        let c = cfg(json!({"wpushAPIkey": "k", "wpushChannel": "wechat"}));
        assert_eq!(
            Wpush.send(&c, &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/api/v1/send"));
        assert_eq!(
            r.json(),
            json!({"title": "UptimeKuma Monitor Down My Site", "content": "[My Site] [🔴 Down] connection refused",
                "apikey": "k", "channel": "wechat"})
        );
    }

    #[tokio::test]
    async fn test_message_and_api_error() {
        let m = mock(200, r#"{"code":1,"message":"bad key"}"#).await;
        let e = Wpush
            .send(&cfg(json!({})), &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("bad key"));
        assert_eq!(m.one().json()["title"], "UptimeKuma Message");
    }
}
