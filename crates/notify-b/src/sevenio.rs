//! Notification provider `SevenIO`. Upstream: server/notification-providers/sevenio.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap, Status};
use kuma_plugin::notify_util::{SENT, cfg_opt, cfg_str, extract_address, send, status};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::{api, copy_keys, local_time};

pub struct Sevenio;

#[async_trait]
impl Notifier for Sevenio {
    fn id(&self) -> &'static str {
        "SevenIO"
    }
    fn name(&self) -> &'static str {
        "SevenIO"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("sevenioApiKey", "SevenIO API Key")
                .required()
                .help("Visit the dashboard under app.seven.io > developer > api key > the green add button"),
            Field::text("sevenioSender", "Sending number or name").placeholder("Uptime Kuma"),
            Field::number("sevenioReceiver", "Receiving number").required().placeholder("0123456789").help(
                "If the receiving number is not located in Germany, you have to add the country code in front of the number (e.g. for the country code 1 from the US use 117612121212 instead of 017612121212)",
            ),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let mut data = JsonMap::new();
        copy_keys(&mut data, config, &[("to", "sevenioReceiver")]);
        data.insert(
            "from".into(),
            json!(cfg_opt(config, "sevenioSender").unwrap_or_else(|| "Uptime Kuma".into())),
        );
        let mut text = ctx.msg.clone();
        if let (Some(m), Some(hb), Some((tz, local))) =
            (&ctx.monitor, &ctx.heartbeat, local_time(ctx))
        {
            let mut address = extract_address(Some(m));
            if !address.is_empty() {
                address = format!("({address}) ");
            }
            let hb_msg = if hb.msg.is_empty() { "N/A" } else { &hb.msg };
            match status(ctx) {
                Some(Status::Down) => {
                    text = format!(
                        "Your service {} {address}went down at {local} ({tz}). Error: {hb_msg}",
                        m.name
                    )
                }
                Some(Status::Up) => {
                    text = format!(
                        "Your service {} {address}went back up at {local} ({tz}).",
                        m.name
                    )
                }
                _ => {}
            }
        }
        data.insert("text".into(), json!(text));
        let req = ctx
            .http
            .post(api("https://gateway.seven.io/api/sms"))
            .header("X-API-Key", cfg_str(config, "sevenioApiKey"))
            .json(&Value::Object(data));
        send(req).await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn test_down_up() {
        let m = mock(200, "100").await;
        let c = cfg(json!({"sevenioApiKey": "k", "sevenioReceiver": 49170}));
        assert_eq!(
            Sevenio.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        Sevenio.send(&c, &ctx_down()).await.ok();
        Sevenio.send(&c, &ctx_up()).await.ok();
        let r = m.reqs();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/api/sms"));
        assert_eq!(r[0].header("x-api-key"), "k");
        assert_eq!(
            r[0].json(),
            json!({"to": 49170, "from": "Uptime Kuma", "text": "Uptime Kuma Testing"})
        );
        assert_eq!(
            r[1].json()["text"],
            "Your service My Site (https://example.com) went down at 2026-01-02 03:04:05 (UTC). Error: connection refused"
        );
        assert_eq!(
            r[2].json()["text"],
            "Your service My Site (https://example.com) went back up at 2026-01-02 03:04:05 (UTC)."
        );
    }
}
