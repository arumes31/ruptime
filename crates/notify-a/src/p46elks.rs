//! Notification provider `Elks`. Upstream: server/notification-providers/46elks.js
use base64::Engine as _;
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};

pub struct P46elks;

const BASE: &str = "https://api.46elks.com";

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let auth = base64::engine::general_purpose::STANDARD.encode(format!(
        "{}:{}",
        cfg_str(config, "elksUsername"),
        cfg_str(config, "elksAuthToken")
    ));
    let form = [
        ("from", cfg_str(config, "elksFromNumber")),
        ("to", cfg_str(config, "elksToNumber")),
        ("message", ctx.msg.clone()),
    ];
    nu::send(
        ctx.http
            .post(format!("{base}/a1/sms"))
            .header("Authorization", format!("Basic {auth}"))
            .form(&form),
    )
    .await?;
    Ok(nu::SENT.into())
}

#[async_trait]
impl Notifier for P46elks {
    fn id(&self) -> &'static str {
        "Elks"
    }
    fn name(&self) -> &'static str {
        "46elks"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("elksUsername", "Username").required(),
            Field::password("elksAuthToken", "Password").required(),
            Field::text("elksFromNumber", "From").required(),
            Field::text("elksToNumber", "To Number").required(),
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
    use serde_json::json;

    #[tokio::test]
    async fn sends_form() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"elksUsername": "u", "elksAuthToken": "p", "elksFromNumber": "ruptime", "elksToNumber": "+46700"}),
        );
        for ctx in [test_ctx(), down_ctx()] {
            assert_eq!(
                send_to(&m.url, &c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/a1/sms"));
        assert_eq!(r[0].header("authorization"), "Basic dTpw");
        assert_eq!(
            r[0].header("content-type"),
            "application/x-www-form-urlencoded"
        );
        let f = |s: &str| {
            vec![
                ("from".into(), "ruptime".into()),
                ("to".into(), "+46700".into()),
                ("message".into(), s.to_string()),
            ]
        };
        assert_eq!(r[0].form(), f("Test message"));
        assert_eq!(r[1].form(), f("[My Site] [🔴 Down] beat msg"));
    }
}
