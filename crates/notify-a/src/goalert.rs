//! Notification provider `GoAlert`. Upstream: server/notification-providers/goalert.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};

pub struct Goalert;

#[async_trait]
impl Notifier for Goalert {
    fn id(&self) -> &'static str {
        "GoAlert"
    }
    fn name(&self) -> &'static str {
        "GoAlert"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("goAlertBaseURL", "Base URL").required(),
            Field::password("goAlertToken", "Token").required(),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let mut form = reqwest::multipart::Form::new().text("summary", ctx.msg.clone());
        if nu::is_up(ctx) {
            form = form.text("action", "close");
        }
        // GoAlert dedups by summary+details by default, so the UP "close" (different summary) would never
        // match the DOWN alert; a per-monitor dedup key ties them together (upstream bug).
        if let Some(m) = &ctx.monitor {
            form = form.text("dedup", format!("ruptime-monitor-{}", m.id));
        }
        let url = format!(
            "{}/api/v2/generic/incoming?token={}",
            cfg_str(config, "goAlertBaseURL"),
            cfg_str(config, "goAlertToken")
        );
        let resp = ctx
            .http
            .post(url)
            .multipart(form)
            .send()
            .await
            .map_err(|e| nu::axios_error(&e))?;
        if !resp.status().is_success() {
            // upstream throws the raw response body
            let body = resp.text().await.unwrap_or_default();
            anyhow::bail!(
                "{}",
                if body.is_empty() {
                    "Error without response".into()
                } else {
                    body
                }
            );
        }
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;
    use serde_json::json;

    #[tokio::test]
    async fn sends_multipart() {
        let m = mock(200, "").await;
        let c = cfg(json!({"goAlertBaseURL": m.url, "goAlertToken": "tok"}));
        assert_eq!(
            Goalert.send(&c, &down_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        Goalert.send(&c, &up_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].uri.as_str()),
            ("POST", "/api/v2/generic/incoming?token=tok")
        );
        assert!(
            r[0].header("content-type")
                .starts_with("multipart/form-data")
        );
        assert!(
            r[0].text()
                .contains("name=\"summary\"\r\n\r\n[My Site] [🔴 Down] beat msg")
        );
        assert!(!r[0].text().contains("name=\"action\""));
        assert!(r[1].text().contains("name=\"action\"\r\n\r\nclose"));
        for req in &r {
            assert!(
                req.text()
                    .contains("name=\"dedup\"\r\n\r\nruptime-monitor-1")
            );
        }
    }

    #[tokio::test]
    async fn error_body_is_message() {
        let m = mock(400, "bad token").await;
        let c = cfg(json!({"goAlertBaseURL": m.url, "goAlertToken": "tok"}));
        assert_eq!(
            Goalert
                .send(&c, &test_ctx())
                .await
                .err()
                .map(|e| e.to_string())
                .as_deref(),
            Some("bad token")
        );
    }
}
