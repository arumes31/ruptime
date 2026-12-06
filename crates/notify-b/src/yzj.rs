//! Notification provider `YZJ`. Upstream: server/notification-providers/yzj.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_str, json_body, post_json};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::local_time;

pub struct Yzj;

#[async_trait]
impl Notifier for Yzj {
    fn id(&self) -> &'static str {
        "YZJ"
    }
    fn name(&self) -> &'static str {
        "YZJ (云之家自定义机器人)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::url("yzjWebHookUrl", "YZJ Webhook URL").required(),
            Field::password("yzjToken", "YZJ Robot token").required(),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let mut msg = ctx.msg.clone();
        if let Some(hb) = &ctx.heartbeat {
            let icon = match hb.status {
                Status::Down => "❌".to_string(),
                Status::Up => "✅".to_string(),
                s => i16::from(s).to_string(),
            };
            let name = ctx
                .monitor
                .as_ref()
                .map(|m| m.name.as_str())
                .unwrap_or("undefined");
            let hb_msg = if hb.msg.is_empty() { "N/A" } else { &hb.msg };
            let (tz, local) = local_time(ctx).unwrap_or_default();
            msg = format!("{icon} {name} \n> {hb_msg}\n> Time ({tz}): {local}");
        }
        // yzjtype=0 => general robot
        // upstream appends `?yzjtype=0&yzjtoken=...` blindly; set the params on the parsed URL so a pasted
        // webhook URL that already carries them still works
        let mut url = url::Url::parse(&cfg_str(config, "yzjWebHookUrl"))?;
        let keep: Vec<(String, String)> = url
            .query_pairs()
            .filter(|(k, _)| k != "yzjtype" && k != "yzjtoken")
            .map(|(k, v)| (k.into(), v.into()))
            .collect();
        url.query_pairs_mut()
            .clear()
            .extend_pairs(keep)
            .append_pair("yzjtype", "0")
            .append_pair("yzjtoken", &cfg_str(config, "yzjToken"));
        let url = url.to_string();
        let data = json_body(post_json(&ctx.http, &url, &json!({"content": msg})).await?).await?;
        let ok = match data.get("success") {
            None | Some(Value::Null) | Some(Value::Bool(false)) => false,
            Some(Value::String(s)) => !s.is_empty(),
            Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
            Some(_) => true,
        };
        if !ok {
            let err = match data.get("errmsg") {
                None | Some(Value::Null) => {
                    "yzj's server did not respond with the expected result".to_string()
                }
                Some(Value::String(s)) => s.clone(),
                Some(v) => v.to_string(),
            };
            anyhow::bail!(err);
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
        let m = mock(200, r#"{"success":true}"#).await;
        let c = cfg(
            json!({"yzjWebHookUrl": format!("{}/gateway/robot/webhook/send", m.url), "yzjToken": "tk"}),
        );
        assert_eq!(Yzj.send(&c, &ctx_down()).await.ok().as_deref(), Some(SENT));
        let r = m.one();
        assert_eq!(
            (r.method.as_str(), r.path()),
            ("POST", "/gateway/robot/webhook/send")
        );
        assert_eq!(
            r.query(),
            vec![
                ("yzjtype".into(), "0".into()),
                ("yzjtoken".into(), "tk".into())
            ]
        );
        assert_eq!(
            r.json(),
            json!({"content": "❌ My Site \n> connection refused\n> Time (UTC): 2026-01-02 03:04:05"})
        );
    }

    #[tokio::test]
    async fn test_message_and_errors() {
        let m = mock(200, r#"{"success":false,"errmsg":"bad token"}"#).await;
        let c = cfg(json!({"yzjWebHookUrl": m.url, "yzjToken": "tk"}));
        let e = Yzj.send(&c, &ctx_test()).await.err().map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("bad token"));
        assert_eq!(m.one().json(), json!({"content": "ruptime Testing"}));
        let m = mock(200, "{}").await;
        let c = cfg(json!({"yzjWebHookUrl": m.url}));
        let e = Yzj.send(&c, &ctx_up()).await.err().map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some("yzj's server did not respond with the expected result")
        );
    }
}
