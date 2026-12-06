//! Notification provider `OneBot`. Upstream: server/notification-providers/onebot.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Onebot;

#[async_trait]
impl Notifier for Onebot {
    fn id(&self) -> &'static str {
        "OneBot"
    }
    fn name(&self) -> &'static str {
        "OneBot"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("httpAddr", "OneBot HTTP Address").required(),
            Field::text("accessToken", "AccessToken")
                .required()
                .help("For safety, must set access token"),
            Field::select(
                "msgType",
                "OneBot Message Type",
                &[("group", "Group"), ("private", "Private")],
            ),
            Field::text("recieverId", "Group/User ID").required(),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let mut url = cfg_str(config, "httpAddr");
        if !url.starts_with("http") {
            url = format!("http://{url}");
        }
        if !url.ends_with('/') {
            url.push('/');
        }
        url.push_str("send_msg");
        let mut data =
            json!({"auto_escape": true, "message": format!("ruptime Alert: {}", ctx.msg)});
        let receiver = config.get("recieverId").cloned().unwrap_or_default();
        if cfg_str(config, "msgType") == "group" {
            data["message_type"] = "group".into();
            data["group_id"] = receiver;
        } else {
            data["message_type"] = "private".into();
            data["user_id"] = receiver;
        }
        let req = ctx
            .http
            .post(url)
            .header(
                "Authorization",
                format!("Bearer {}", cfg_str(config, "accessToken")),
            )
            .json(&data);
        nu::send(req).await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn group_and_private() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"httpAddr": m.url, "accessToken": "t", "msgType": "group", "recieverId": "42"}),
        );
        assert_eq!(
            Onebot.send(&c, &up_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        let mut p = c.clone();
        p.insert("msgType".into(), "private".into());
        Onebot.send(&p, &test_ctx()).await.ok();
        let r = m.requests();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/send_msg"));
        assert_eq!(r[0].header("authorization"), "Bearer t");
        assert_eq!(
            r[0].json(),
            json!({"auto_escape": true, "message": "ruptime Alert: [My Site] [✅ Up] beat msg", "message_type": "group", "group_id": "42"})
        );
        assert_eq!(r[1].json()["message_type"], "private");
        assert_eq!(r[1].json()["user_id"], "42");
    }
}
