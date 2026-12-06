//! Notification provider `GoogleChat`. Upstream: server/notification-providers/google-chat.js
use std::time::Duration;

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_bool, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct GoogleChat;

/// POST, retrying on HTTP 429 up to `googleChatMaxRetries` (default 1, max 10) with a 60-180 s delay.
async fn post(
    config: &JsonMap,
    ctx: &NotifyContext,
    data: &Value,
    delay: impl Fn() -> Duration,
) -> anyhow::Result<()> {
    let mut retries = config
        .get("googleChatMaxRetries")
        .and_then(|v| v.as_f64().or_else(|| v.as_str()?.parse().ok()))
        .unwrap_or(0.0);
    if retries == 0.0 {
        retries = 1.0;
    }
    let mut retries = retries.min(10.0);
    let url = cfg_str(config, "googleChatWebhookURL");
    loop {
        let resp = ctx
            .http
            .post(&url)
            .json(data)
            .send()
            .await
            .map_err(|e| nu::axios_error(&e))?;
        let status = resp.status();
        if status.is_success() {
            return Ok(());
        }
        let body = resp.text().await.unwrap_or_default();
        retries -= 1.0;
        if status.as_u16() != 429 || retries <= 0.0 {
            return Err(nu::http_status_error(status, &body));
        }
        tokio::time::sleep(delay()).await;
    }
}

async fn send_with(
    config: &JsonMap,
    ctx: &NotifyContext,
    delay: impl Fn() -> Duration,
) -> anyhow::Result<String> {
    if cfg_bool(config, "googleChatUseTemplate")
        && let Some(tpl) = cfg_opt(config, "googleChatTemplate")
    {
        let text = nu::render_template(&tpl, ctx)?;
        post(config, ctx, &json!({"text": text}), delay).await?;
        return Ok(nu::SENT.into());
    }
    let title = match (&ctx.monitor, &ctx.heartbeat) {
        (Some(m), Some(h)) if h.status == Status::Up => format!("✅ {} is back online", m.name),
        (Some(m), Some(_)) => format!("🔴 {} went down", m.name),
        _ => "ruptime Alert".into(),
    };
    let mut widgets =
        vec![json!({"textParagraph": {"text": format!("<b>Message:</b>\n{}", ctx.msg)}})];
    if let Some(h) = &ctx.heartbeat {
        let hb = nu::heartbeat_json(h, ctx);
        widgets.push(json!({"textParagraph": {"text": format!("<b>Time ({}):</b>\n{}",
            hb["timezone"].as_str().unwrap_or_default(), hb["localDateTime"].as_str().unwrap_or_default())}}));
    }
    let address = nu::extract_address(ctx.monitor.as_ref());
    if !address.is_empty() {
        widgets.push(json!({"textParagraph": {"text": format!("<b>Address:</b>\n{address}")}}));
    }
    if let Some(base) = ctx.base_url.as_deref().filter(|b| !b.is_empty()) {
        let path = ctx
            .monitor
            .as_ref()
            .map(|m| format!("/dashboard/{}", m.id))
            .unwrap_or_else(|| "/".into());
        widgets.push(json!({"buttonList": {"buttons": [{"text": "Visit ruptime", "onClick": {"openLink": {"url": format!("{base}{path}")}}}]}}));
    }
    let data = json!({
        "fallbackText": title,
        "cardsV2": [{"card": {"header": {"title": title}, "sections": [{"widgets": widgets}]}}],
    });
    post(config, ctx, &data, delay).await?;
    Ok(nu::SENT.into())
}

#[async_trait]
impl Notifier for GoogleChat {
    fn id(&self) -> &'static str {
        "GoogleChat"
    }
    fn name(&self) -> &'static str {
        "Google Chat (Google Workspace)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("googleChatWebhookURL", "Webhook URL").required(),
            Field::number("googleChatMaxRetries", "Maximum Retries")
                .required()
                .default_value(1),
            Field::bool(
                "googleChatUseTemplate",
                "Template plain text instead of using cards",
            ),
            Field::textarea("googleChatTemplate", "Message Template")
                .required()
                .show_when("googleChatUseTemplate", &["true"]),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        send_with(config, ctx, || {
            Duration::from_millis(60_000 + rand::random_range(0..120_000))
        })
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn cards_and_template() {
        let m = mock(200, "{}").await;
        let mut c =
            cfg(json!({"googleChatWebhookURL": format!("{}/v1/spaces/x/messages?key=k", m.url)}));
        let mut ctx = down_ctx();
        ctx.base_url = Some("https://ruptime.test".into());
        assert_eq!(
            GoogleChat.send(&c, &ctx).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        GoogleChat.send(&c, &test_ctx()).await.ok();
        c.insert("googleChatUseTemplate".into(), true.into());
        c.insert("googleChatTemplate".into(), "{{status}} {{name}}".into());
        GoogleChat.send(&c, &up_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].uri.as_str()),
            ("POST", "/v1/spaces/x/messages?key=k")
        );
        let b = r[0].json();
        assert_eq!(b["fallbackText"], "🔴 My Site went down");
        let w = &b["cardsV2"][0]["card"]["sections"][0]["widgets"];
        assert_eq!(
            w[1]["textParagraph"]["text"],
            "<b>Time (UTC):</b>\n2023-11-14 22:13:20"
        );
        assert_eq!(
            w[2]["textParagraph"]["text"],
            "<b>Address:</b>\nhttps://example.com"
        );
        assert_eq!(
            w[3]["buttonList"]["buttons"][0]["onClick"]["openLink"]["url"],
            "https://ruptime.test/dashboard/1"
        );
        let b = r[1].json();
        assert_eq!(b["fallbackText"], "ruptime Alert");
        assert_eq!(
            b["cardsV2"][0]["card"]["sections"][0]["widgets"],
            json!([{"textParagraph": {"text": "<b>Message:</b>\nTest message"}}])
        );
        assert_eq!(r[2].json(), json!({"text": "✅ Up My Site"}));
    }

    #[tokio::test]
    async fn retries_on_429() {
        let m = mock(429, "slow down").await;
        let c = cfg(json!({"googleChatWebhookURL": m.url, "googleChatMaxRetries": 3}));
        let e = send_with(&c, &test_ctx(), || Duration::ZERO)
            .await
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert_eq!(m.requests().len(), 3);
        assert!(e.contains("HTTP 429"), "{e}");
    }
}
