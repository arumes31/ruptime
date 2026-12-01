//! Notification provider `egosms`. Upstream: server/notification-providers/egosms.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};

const BASE: &str = "https://www.egosms.co";

pub struct Egosms;

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let sender = cfg_opt(config, "egosmsSender").unwrap_or_else(|| "EGOSMS".into());
    let query = [
        ("number", cfg_str(config, "egosmsPhoneNumber")),
        ("message", ctx.msg.clone()),
        ("username", cfg_str(config, "egosmsUsername")),
        ("password", cfg_str(config, "egosmsPassword")),
        ("sender", sender),
        ("priority", "0".into()),
    ];
    let qs = url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(&query)
        .finish();
    let resp = nu::send(ctx.http.get(format!("{base}/api/v1/plain/?{qs}"))).await?;
    // upstream returns `response.data || okMsg`
    let text = resp.text().await.unwrap_or_default();
    Ok(if text.is_empty() {
        nu::SENT.into()
    } else {
        text
    })
}

#[async_trait]
impl Notifier for Egosms {
    fn id(&self) -> &'static str {
        "egosms"
    }
    fn name(&self) -> &'static str {
        "EgoSMS (Uganda)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("egosmsUsername", "API Username").required(),
            Field::password("egosmsPassword", "Password").required(),
            Field::text("egosmsSender", "From Name/Number").placeholder("EGOSMS"),
            Field::text("egosmsPhoneNumber", "Recipient Number")
                .required()
                .placeholder("2567XXXXXXXX"),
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
    async fn sends_query() {
        let m = mock(200, "OK").await;
        let c = cfg(
            json!({"egosmsUsername": "u", "egosmsPassword": "p", "egosmsPhoneNumber": "256700"}),
        );
        assert_eq!(
            send_to(&m.url, &c, &down_ctx()).await.ok().as_deref(),
            Some("OK")
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("GET", "/api/v1/plain/"));
        let q: Vec<(String, String)> = r.query();
        let get = |k: &str| {
            q.iter()
                .find(|(a, _)| a == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        assert_eq!(get("number"), "256700");
        assert_eq!(get("message"), "[My Site] [🔴 Down] beat msg");
        assert_eq!(get("sender"), "EGOSMS");
        assert_eq!(get("priority"), "0");
    }

    #[tokio::test]
    async fn empty_body_is_ok_message() {
        let m = mock(200, "").await;
        let c = cfg(json!({"egosmsSender": "Me"}));
        assert_eq!(
            send_to(&m.url, &c, &test_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        assert!(m.one().query().contains(&("sender".into(), "Me".into())));
    }
}
