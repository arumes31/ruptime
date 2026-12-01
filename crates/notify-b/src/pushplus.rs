//! Notification provider `PushPlus`. Upstream: server/notification-providers/pushplus.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap, Status};
use kuma_plugin::notify_util::{SENT, post_json, status};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::{api, copy_keys};

pub struct Pushplus;

#[async_trait]
impl Notifier for Pushplus {
    fn id(&self) -> &'static str {
        "PushPlus"
    }
    fn name(&self) -> &'static str {
        "PushPlus (推送加)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::password("pushPlusSendKey", "SendKey").required()]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let name = ctx
            .monitor
            .as_ref()
            .map(|m| m.name.as_str())
            .unwrap_or("undefined");
        let title = match status(ctx) {
            Some(Status::Up) => format!("UptimeKuma Monitor Up {name}"),
            Some(Status::Down) => format!("UptimeKuma Monitor Down {name}"),
            _ => "UptimeKuma Message".into(),
        };
        let mut data = JsonMap::new();
        copy_keys(&mut data, config, &[("token", "pushPlusSendKey")]);
        data.insert("title".into(), json!(title));
        data.insert("content".into(), json!(ctx.msg));
        data.insert("template".into(), json!("html"));
        post_json(
            &ctx.http,
            &api("https://www.pushplus.plus/send"),
            &Value::Object(data),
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
    async fn test_and_down() {
        let m = mock(200, r#"{"code":200}"#).await;
        let c = cfg(json!({"pushPlusSendKey": "k"}));
        assert_eq!(
            Pushplus.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        Pushplus.send(&c, &ctx_down()).await.ok();
        let r = m.reqs();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/send"));
        assert_eq!(
            r[0].json(),
            json!({"token": "k", "title": "UptimeKuma Message", "content": "Uptime Kuma Testing", "template": "html"})
        );
        assert_eq!(r[1].json()["title"], "UptimeKuma Monitor Down My Site");
    }
}
