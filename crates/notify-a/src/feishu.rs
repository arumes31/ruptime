//! Notification provider `Feishu`. Upstream: server/notification-providers/feishu.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, Heartbeat, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Feishu;

/// JavaScript number-to-string (integers without ".0").
pub(crate) fn js_num(v: &Value) -> String {
    match v.as_f64() {
        Some(f) if f.fract() == 0.0 && f.abs() < 1e15 => format!("{}", f as i64),
        Some(f) => f.to_string(),
        None => v.to_string(),
    }
}

fn content(h: &Heartbeat, ctx: &NotifyContext) -> String {
    let hb = nu::heartbeat_json(h, ctx);
    let ping = if hb["ping"].is_null() {
        "N/A".into()
    } else {
        format!("{} ms", js_num(&hb["ping"]))
    };
    [
        format!("**Message**: {}", hb["msg"].as_str().unwrap_or_default()),
        format!("**Ping**: {ping}"),
        format!(
            "**Time ({})**: {}",
            hb["timezone"].as_str().unwrap_or_default(),
            hb["localDateTime"].as_str().unwrap_or_default()
        ),
    ]
    .join("\n")
}

#[async_trait]
impl Notifier for Feishu {
    fn id(&self) -> &'static str {
        "Feishu"
    }
    fn name(&self) -> &'static str {
        "Feishu (飞书)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::text("feishuWebHookUrl", "Feishu WebHookURL").required()]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let url = cfg_str(config, "feishuWebHookUrl");
        let Some(h) = &ctx.heartbeat else {
            nu::post_json(
                &ctx.http,
                &url,
                &json!({"msg_type": "text", "content": {"text": ctx.msg}}),
            )
            .await?;
            return Ok(nu::SENT.into());
        };
        let (word, template) = match h.status {
            Status::Down => ("Down", "red"),
            Status::Up => ("UP", "green"),
            _ => return Ok(nu::SENT.into()),
        };
        let name = ctx
            .monitor
            .as_ref()
            .map(|m| m.name.as_str())
            .unwrap_or_default();
        let body = json!({
            "msg_type": "interactive",
            "card": {
                "config": {"update_multi": false, "wide_screen_mode": true},
                "header": {
                    "title": {"tag": "plain_text", "content": format!("ruptime Alert: [{word}] {name}")},
                    "template": template,
                },
                "elements": [{"tag": "div", "text": {"tag": "lark_md", "content": content(h, ctx)}}],
            },
        });
        nu::post_json(&ctx.http, &url, &body).await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn text_and_cards() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"feishuWebHookUrl": format!("{}/hook/abc", m.url)}));
        for ctx in [test_ctx(), down_ctx(), up_ctx()] {
            assert_eq!(
                Feishu.send(&c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/hook/abc"));
        assert_eq!(
            r[0].json(),
            json!({"msg_type": "text", "content": {"text": "Test message"}})
        );
        let card = &r[1].json()["card"];
        assert_eq!(
            card["header"]["title"]["content"],
            "ruptime Alert: [Down] My Site"
        );
        assert_eq!(card["header"]["template"], "red");
        assert_eq!(
            card["elements"][0]["text"]["content"],
            "**Message**: beat msg\n**Ping**: 42 ms\n**Time (UTC)**: 2023-11-14 22:13:20"
        );
        assert_eq!(
            r[2].json()["card"]["header"]["title"]["content"],
            "ruptime Alert: [UP] My Site"
        );
    }
}
