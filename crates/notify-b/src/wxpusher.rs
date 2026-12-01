//! Notification provider `WxPusher`. Upstream: server/notification-providers/wxpusher.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_str, json_body, post_json};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

use crate::util::api;
use crate::wpush::{js_string, status_title};

pub struct Wxpusher;

/// WxPusher's simple-push accepts at most 10 SPTs per request.
const SPT_PER_REQUEST: usize = 10;

#[async_trait]
impl Notifier for Wxpusher {
    fn id(&self) -> &'static str {
        "WxPusher"
    }
    fn name(&self) -> &'static str {
        "WxPusher SPT Push (WxPusher极简推送)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::password("wxpusherSPT", "WxPusher SPT").required().placeholder("SPT_xxxxxxxxxxxx").help(
            "WxPusher Simple Push (SPT) delivers through the standalone WxPusher app across 6 platforms — Android, iOS, HarmonyOS, Windows, macOS and Linux. Scan the QR code to get your SPT and you are ready to send. Separate multiple SPTs with a comma (,).",
        )]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let spts = cfg_str(config, "wxpusherSPT");
        let spts: Vec<&str> = spts
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .collect();
        if spts.is_empty() {
            anyhow::bail!("No WxPusher SPT is configured");
        }
        let summary: String = status_title(ctx).chars().take(100).collect();
        let url = api("https://wxpusher.zjiecode.com/api/send/message/simple-push");
        // batches, so more than 10 SPTs are all delivered
        for chunk in spts.chunks(SPT_PER_REQUEST) {
            let body =
                json!({"content": ctx.msg, "summary": summary, "contentType": 1, "sptList": chunk});
            let data = json_body(post_json(&ctx.http, &url, &body).await?).await?;
            if data.get("code") != Some(&json!(1000)) {
                anyhow::bail!(js_string(data.get("msg")));
            }
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn batches_of_ten() {
        let m = mock(200, r#"{"code":1000}"#).await;
        let list: Vec<String> = (0..12).map(|i| format!("SPT_{i}")).collect();
        let c = cfg(json!({"wxpusherSPT": list.join(" , ")}));
        assert_eq!(
            Wxpusher.send(&c, &ctx_up()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.reqs();
        assert_eq!(r.len(), 2);
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/api/send/message/simple-push")
        );
        let j = r[0].json();
        assert_eq!(j["summary"], "ruptime Monitor Up My Site");
        assert_eq!(j["contentType"], 1);
        assert_eq!(j["sptList"].as_array().map(Vec::len), Some(10));
        assert_eq!(r[1].json()["sptList"], json!(["SPT_10", "SPT_11"]));
    }

    #[tokio::test]
    async fn errors() {
        let e = Wxpusher
            .send(&cfg(json!({"wxpusherSPT": " , "})), &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("No WxPusher SPT is configured"));
        let m = mock(200, r#"{"code":1001,"msg":"invalid spt"}"#).await;
        let e = Wxpusher
            .send(&cfg(json!({"wxpusherSPT": "SPT_x"})), &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("invalid spt"));
        assert_eq!(m.one().json()["summary"], "ruptime Message");
    }
}
