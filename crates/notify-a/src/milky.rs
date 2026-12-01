//! Notification provider `Milky`. Upstream: server/notification-providers/milky.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Milky;

#[async_trait]
impl Notifier for Milky {
    fn id(&self) -> &'static str {
        "Milky"
    }
    fn name(&self) -> &'static str {
        "Milky(QQ)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("httpAddr", "Milky HTTP Address(Without the '/api' suffix)").required(),
            Field::password("accessToken", "AccessToken")
                .required()
                .help("For safety, must set access token"),
            Field::select(
                "msgType",
                "Milky Message Type",
                &[("group", "Group"), ("private", "Private")],
            ),
            Field::text("recieverId", "Group/User ID")
                .required()
                .help("Read more: https://milky.ntqqrev.org/"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let mut url = cfg_str(config, "httpAddr");
        if !url.starts_with("http") {
            url = format!("http://{url}");
        }
        // upstream quirk: "/api/" is only added when the address has no trailing slash
        if !url.ends_with('/') {
            url.push_str("/api/");
        }
        let group = cfg_str(config, "msgType") == "group";
        url.push_str(if group {
            "send_group_message"
        } else {
            "send_private_message"
        });
        let mut data = json!({"message": [{"type": "text", "data": {"text": format!("ruptime Alert: {}", ctx.msg)}}]});
        // Milky's API types group_id/user_id as int64; the form stores text, so send numeric ids as numbers.
        let receiver = match config.get("recieverId") {
            Some(Value::String(s)) => s
                .trim()
                .parse::<i64>()
                .map_or_else(|_| Value::from(s.clone()), Value::from),
            other => other.cloned().unwrap_or_default(),
        };
        data[if group { "group_id" } else { "user_id" }] = receiver;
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
            Milky.send(&c, &down_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        let mut p = c.clone();
        p.insert("msgType".into(), "private".into());
        Milky.send(&p, &test_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/api/send_group_message")
        );
        assert_eq!(r[0].header("authorization"), "Bearer t");
        assert_eq!(
            r[0].json(),
            json!({"message": [{"type": "text", "data": {"text": "ruptime Alert: [My Site] [🔴 Down] beat msg"}}], "group_id": 42})
        );
        assert_eq!(r[1].path(), "/api/send_private_message");
        assert_eq!(r[1].json()["user_id"], 42);
    }
}
