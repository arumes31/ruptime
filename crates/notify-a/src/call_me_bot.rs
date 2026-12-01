//! Notification provider `CallMeBot`. Upstream: server/notification-providers/call-me-bot.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};

pub struct CallMeBot;

#[async_trait]
impl Notifier for CallMeBot {
    fn id(&self) -> &'static str {
        "CallMeBot"
    }
    fn name(&self) -> &'static str {
        "CallMeBot (WhatsApp, Telegram Call, Facebook Messenger)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::text("callMeBotEndpoint", "Endpoint")
            .required()
            .help("Generate an endpoint for WhatsApp, Telegram Call or Facebook Messenger at https://www.callmebot.com. You might get rate limited.")]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let mut url = url::Url::parse(&cfg_str(config, "callMeBotEndpoint"))
            .map_err(|e| anyhow::anyhow!("Invalid URL: {e}"))?;
        // URLSearchParams.set: first `text` replaced in place, other `text` pairs dropped, else appended
        let mut pairs: Vec<(String, String)> = vec![];
        let mut set = false;
        for (k, v) in url.query_pairs().into_owned() {
            if k != "text" {
                pairs.push((k, v));
            } else if !set {
                pairs.push((k, ctx.msg.clone()));
                set = true;
            }
        }
        if !set {
            pairs.push(("text".into(), ctx.msg.clone()));
        }
        url.query_pairs_mut().clear().extend_pairs(pairs);
        nu::send(ctx.http.get(url)).await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;
    use serde_json::json;

    #[tokio::test]
    async fn sets_text() {
        let m = mock(200, "ok").await;
        let c = cfg(
            json!({"callMeBotEndpoint": format!("{}/whatsapp.php?phone=1&text=old&apikey=k", m.url)}),
        );
        for ctx in [test_ctx(), down_ctx()] {
            assert_eq!(
                CallMeBot.send(&c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("GET", "/whatsapp.php")
        );
        let q = |t: &str| {
            vec![
                ("phone".to_string(), "1".to_string()),
                ("text".into(), t.to_string()),
                ("apikey".into(), "k".into()),
            ]
        };
        assert_eq!(r[0].query(), q("Test message"));
        assert_eq!(r[1].query(), q("[My Site] [🔴 Down] beat msg"));
    }
}
