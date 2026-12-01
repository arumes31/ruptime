//! Notification provider `stackfield`. Upstream: server/notification-providers/stackfield.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_str, post_json};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Stackfield;

#[async_trait]
impl Notifier for Stackfield {
    fn id(&self) -> &'static str {
        "stackfield"
    }
    fn name(&self) -> &'static str {
        "Stackfield"
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::text("stackfieldwebhookURL", "Webhook URL")
            .required()
            .help("More info about Webhooks on: https://www.stackfield.com/developer-api#AnchorAPI2")]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        // Stackfield formatting: https://www.stackfield.com/help/formatting-messages-2001
        let mut text = "+ruptime Alert+".to_string();
        if let Some(m) = ctx.monitor.as_ref().filter(|m| !m.name.is_empty()) {
            text.push_str(&format!("\n*{}*", m.name));
        }
        text.push_str(&format!("\n{}", ctx.msg));
        if let Some(base) = ctx.base_url.as_deref().filter(|b| !b.is_empty()) {
            let path = ctx
                .monitor
                .as_ref()
                .map(|m| format!("/dashboard/{}", m.id))
                .unwrap_or_else(|| "/".into());
            text.push_str(&format!("\n{base}{path}"));
        }
        post_json(
            &ctx.http,
            &cfg_str(config, "stackfieldwebhookURL"),
            &json!({"Title": text}),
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
    async fn messages() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"stackfieldwebhookURL": format!("{}/sf", m.url)}));
        assert_eq!(
            Stackfield.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        Stackfield.send(&c, &ctx_down()).await.ok();
        let r = m.reqs();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/sf"));
        assert_eq!(
            r[0].json(),
            json!({"Title": "+ruptime Alert+\nruptime Testing"})
        );
        assert_eq!(
            r[1].json(),
            json!({"Title": "+ruptime Alert+\n*My Site*\n[My Site] [🔴 Down] connection refused\nhttps://ruptime.example/dashboard/7"})
        );
    }
}
