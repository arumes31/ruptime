//! Notification provider `WeCom`. Upstream: server/notification-providers/wecom.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap, Status};
use kuma_plugin::notify_util::{SENT, cfg_str, post_json, status};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::api;

pub struct Wecom;

/// Upstream `composeMessage`.
fn compose(config: &JsonMap, ctx: &NotifyContext) -> Value {
    let title = match status(ctx) {
        Some(Status::Up) => "UptimeKuma Monitor Up",
        Some(Status::Down) => "UptimeKuma Monitor Down",
        _ => "UptimeKuma Message",
    };
    let mut text = json!({"content": format!("{title}\n{}", ctx.msg)});
    let list = cfg_str(config, "weComMentionedMobileList");
    let mobiles: Vec<&str> = list
        .split(',')
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .collect();
    if !mobiles.is_empty() {
        text["mentioned_mobile_list"] = json!(mobiles);
    }
    json!({"msgtype": "text", "text": text})
}

#[async_trait]
impl Notifier for Wecom {
    fn id(&self) -> &'static str {
        "WeCom"
    }
    fn name(&self) -> &'static str {
        "WeCom (企业微信群机器人)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("weComBotKey", "WeCom Bot Key").required(),
            Field::text("weComMentionedMobileList", "WeCom Mentioned Mobile List")
                .placeholder("13800001111,13900002222,@all")
                .help("Enter phone numbers to mention. Separate multiple numbers with commas. Use @all to mention everyone."),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let url = api(&format!(
            "https://qyapi.weixin.qq.com/cgi-bin/webhook/send?key={}",
            cfg_str(config, "weComBotKey")
        ));
        post_json(&ctx.http, &url, &compose(config, ctx)).await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn test_message() {
        let m = mock(200, r#"{"errcode":0}"#).await;
        let c = cfg(json!({"weComBotKey": "abc", "weComMentionedMobileList": " 138 , ,@all"}));
        assert_eq!(
            Wecom.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!(
            (r.method.as_str(), r.path()),
            ("POST", "/cgi-bin/webhook/send")
        );
        assert_eq!(r.query(), vec![("key".into(), "abc".into())]);
        assert_eq!(
            r.json(),
            json!({"msgtype": "text", "text": {"content": "UptimeKuma Message\nUptime Kuma Testing", "mentioned_mobile_list": ["138", "@all"]}})
        );
    }

    #[tokio::test]
    async fn down_and_up_titles() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"weComBotKey": "abc"}));
        Wecom.send(&c, &ctx_down()).await.ok();
        Wecom.send(&c, &ctx_up()).await.ok();
        let r = m.reqs();
        assert_eq!(
            r[0].json()["text"],
            json!({"content": "UptimeKuma Monitor Down\n[My Site] [🔴 Down] connection refused"})
        );
        assert!(
            r[1].json()["text"]["content"]
                .as_str()
                .is_some_and(|s| s.starts_with("UptimeKuma Monitor Up\n"))
        );
    }
}
