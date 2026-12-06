//! Notification provider `discord`. Upstream: server/notification-providers/discord.js
//! `fluxer.js` is the same webhook format minus threads, flags and embed timestamps; it reuses `send_webhook`.
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_bool, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

/// Discord message flag: no push/desktop notification.
const SUPPRESS_NOTIFICATIONS_FLAG: i64 = 1 << 12;

pub struct Discord;

/// Config key prefix ("discord" / "fluxer") and whether Discord-only features apply.
pub(crate) struct Flavor {
    pub prefix: &'static str,
    pub discord: bool,
}

pub(crate) fn format_options() -> [(&'static str, &'static str); 3] {
    [
        ("normal", "Normal (rich embeds)"),
        ("minimalist", "Minimalist (short status)"),
        ("custom", "Custom template"),
    ]
}

pub(crate) async fn send_webhook(
    f: &Flavor,
    config: &JsonMap,
    ctx: &NotifyContext,
) -> anyhow::Result<String> {
    let key = |k: &str| format!("{}{k}", f.prefix);
    let display_name = cfg_opt(config, &key("Username")).unwrap_or_else(|| "ruptime".into());
    let mut webhook = url::Url::parse(&cfg_str(config, &key("WebhookUrl")))?;
    let channel_type = cfg_str(config, "discordChannelType");
    if f.discord && channel_type == "postToThread" {
        webhook
            .query_pairs_mut()
            .append_pair("thread_id", &cfg_str(config, "threadId"));
    }
    // if the webhook can't be inspected, assume it has an avatar
    let has_avatar = match nu::send(ctx.http.get(webhook.as_str())).await {
        Ok(resp) => nu::json_body(resp)
            .await
            .map(|d| nu_truthy(&d["avatar"]))
            .unwrap_or(true),
        Err(_) => true,
    };
    let format = cfg_opt(config, &key("MessageFormat")).unwrap_or_else(|| {
        if cfg_bool(config, &key("UseMessageTemplate")) {
            "custom".into()
        } else {
            "normal".into()
        }
    });
    let template = cfg_str(config, &key("MessageTemplate")).trim().to_string();

    let finish = |mut payload: Value, with_prefix: bool| {
        if let Value::Object(o) = &mut payload {
            if !has_avatar && let Some(icon) = nu::icon_url(ctx) {
                o.insert("avatar_url".into(), icon.into());
            }
            if f.discord
                && channel_type == "createNewForumPost"
                && let Some(name) = config.get("postName").filter(|v| !v.is_null())
            {
                o.insert("thread_name".into(), name.clone());
            }
            if with_prefix && let Some(p) = cfg_opt(config, &key("PrefixMessage")) {
                o.insert("content".into(), p.into());
            }
            if f.discord && cfg_bool(config, "discordSuppressNotifications") {
                o.insert("flags".into(), SUPPRESS_NOTIFICATIONS_FLAG.into());
            }
        }
        payload
    };

    let (Some(h), Some(m)) = (&ctx.heartbeat, &ctx.monitor) else {
        let content = match format.as_str() {
            "minimalist" => format!("Test: {}", ctx.msg),
            "custom" if !template.is_empty() => nu::render_template(&template, ctx)?,
            _ => ctx.msg.clone(),
        };
        nu::post_json(
            &ctx.http,
            webhook.as_str(),
            &finish(json!({"username": display_name, "content": content}), false),
        )
        .await?;
        return Ok(nu::SENT.into());
    };

    if format == "minimalist" {
        let content = if h.status == Status::Down {
            format!("🔴 {} is down.", m.name)
        } else {
            format!("🟢 {} is up.", m.name)
        };
        nu::post_json(
            &ctx.http,
            webhook.as_str(),
            &finish(json!({"username": display_name, "content": content}), false),
        )
        .await?;
        return Ok(nu::SENT.into());
    }
    if format == "custom" && !template.is_empty() {
        let content = nu::render_template(&template, ctx)?;
        nu::post_json(
            &ctx.http,
            webhook.as_str(),
            &finish(json!({"username": display_name, "content": content}), false),
        )
        .await?;
        return Ok(nu::SENT.into());
    }

    let hb = nu::heartbeat_json(h, ctx);
    let address = nu::extract_address(Some(m));
    let mut fields = vec![json!({"name": "Service Name", "value": m.name})];
    if !cfg_bool(config, "disableUrl") && !address.is_empty() {
        let name = if m.kind == "push" {
            "Service Type"
        } else {
            "Service URL"
        };
        fields.push(json!({"name": name, "value": address}));
    }
    let time_field = json!({"name": format!("Time ({})", hb["timezone"].as_str().unwrap_or_default()), "value": hb["localDateTime"]});
    let (title, color) = match h.status {
        Status::Down => {
            fields.push(
                json!({"name": "Went Offline", "value": format!("<t:{}:F>", h.time.timestamp())}),
            );
            fields.push(time_field);
            fields.push(json!({"name": "Error", "value": hb["msg"]}));
            (
                format!("❌ Your service {} went down. ❌", m.name),
                16_711_680,
            )
        }
        Status::Up => {
            if let Some(down) = ctx
                .last_down_time
                .map(|t| t.timestamp())
                .filter(|t| *t != 0)
            {
                fields.push(json!({"name": "Went Offline", "value": format!("<t:{down}:F>")}));
                fields.push(json!({"name": "Downtime Duration", "value": format_duration(h.time.timestamp() - down)}));
            }
            fields.push(time_field);
            if let Some(p) = h.ping {
                fields.push(json!({"name": "Ping", "value": format!("{} ms", crate::feishu::js_num(&p.into()))}));
            }
            (format!("✅ Your service {} is up! ✅", m.name), 65_280)
        }
        _ => return Ok(nu::SENT.into()),
    };
    let mut embed = json!({"title": title, "color": color, "fields": fields});
    if f.discord
        && let Value::Object(e) = &mut embed
    {
        e.insert("timestamp".into(), hb["time"].clone());
    }
    let payload = finish(json!({"username": display_name, "embeds": [embed]}), true);
    nu::post_json(&ctx.http, webhook.as_str(), &payload).await?;
    Ok(nu::SENT.into())
}

/// JavaScript `!!value`.
fn nu_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

#[async_trait]
impl Notifier for Discord {
    fn id(&self) -> &'static str {
        "discord"
    }
    fn name(&self) -> &'static str {
        "Discord"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("discordWebhookUrl", "Discord Webhook URL").required(),
            Field::text("discordUsername", "Bot Display Name").placeholder("ruptime"),
            Field::text("discordPrefixMessage", "Prefix Custom Message").placeholder("Hello @everyone is…"),
            Field::select("discordMessageFormat", "Message Format", &format_options()).default_value("normal"),
            Field::textarea("discordMessageTemplate", "Message Template")
                .help(
                    "If enabled, the message will be sent using a custom template (LiquidJS). Leave blank to use the default ruptime format.",
                )
                .show_when("discordMessageFormat", &["custom"]),
            Field::select(
                "discordChannelType",
                "Select message type",
                &[
                    ("channel", "Send to channel"),
                    ("createNewForumPost", "Create new forum post"),
                    ("postToThread", "Post to existing thread / forum post"),
                ],
            )
            .default_value("channel"),
            Field::text("postName", "Forum post name")
                .show_when("discordChannelType", &["createNewForumPost"]),
            Field::text("threadId", "Thread / Forum post ID")
                .placeholder("e.g. 1177566663751782411")
                .show_when("discordChannelType", &["postToThread"]),
            Field::bool("disableUrl", "Disable URL in Notification").default_value(false),
            Field::bool("discordSuppressNotifications", "Suppress Notifications").default_value(false),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        send_webhook(
            &Flavor {
                prefix: "discord",
                discord: true,
            },
            config,
            ctx,
        )
        .await
    }
}

/// Upstream `formatDuration`: "1h 2m", "5m 3s", "0s" (seconds only below an hour).
fn format_duration(secs: i64) -> String {
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    let mut parts = vec![];
    if h > 0 {
        parts.push(format!("{h}h"));
    }
    if m > 0 {
        parts.push(format!("{m}m"));
    }
    if s > 0 && h == 0 {
        parts.push(format!("{s}s"));
    }
    if parts.is_empty() {
        "0s".into()
    } else {
        parts.join(" ")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    fn posts(m: &Mock) -> Vec<Captured> {
        m.requests()
            .into_iter()
            .filter(|r| r.method == "POST")
            .collect()
    }

    #[tokio::test]
    async fn test_message_and_avatar_check() {
        let m = mock(200, r#"{"avatar": null}"#).await;
        let c = cfg(
            json!({"discordWebhookUrl": format!("{}/api/webhooks/1/tok", m.url), "discordChannelType": "postToThread",
            "threadId": "99", "discordSuppressNotifications": true}),
        );
        assert_eq!(
            Discord.send(&c, &test_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].uri.as_str()),
            ("GET", "/api/webhooks/1/tok?thread_id=99")
        );
        assert_eq!(
            (r[1].method.as_str(), r[1].uri.as_str()),
            ("POST", "/api/webhooks/1/tok?thread_id=99")
        );
        assert_eq!(
            r[1].json(),
            json!({"username": "ruptime", "content": "Test message", "flags": 4096})
        );
    }

    #[tokio::test]
    async fn down_and_up_embeds() {
        let m = mock(200, r#"{"avatar": "abc"}"#).await;
        let c = cfg(
            json!({"discordWebhookUrl": m.url, "discordPrefixMessage": "@here", "discordChannelType": "createNewForumPost",
            "postName": "Outage"}),
        );
        Discord.send(&c, &down_ctx()).await.ok();
        Discord.send(&c, &up_ctx()).await.ok();
        let p = posts(&m);
        let d = p[0].json();
        assert_eq!(
            (d["content"].as_str(), d["thread_name"].as_str()),
            (Some("@here"), Some("Outage"))
        );
        assert!(d.get("avatar_url").is_none());
        let e = &d["embeds"][0];
        assert_eq!(e["title"], "❌ Your service My Site went down. ❌");
        assert_eq!(e["color"], 16_711_680);
        assert_eq!(e["timestamp"], "2023-11-14 22:13:20.000");
        assert_eq!(
            e["fields"],
            json!([
                {"name": "Service Name", "value": "My Site"},
                {"name": "Service URL", "value": "https://example.com"},
                {"name": "Went Offline", "value": "<t:1700000000:F>"},
                {"name": "Time (UTC)", "value": "2023-11-14 22:13:20"},
                {"name": "Error", "value": "beat msg"},
            ])
        );
        let e = &p[1].json()["embeds"][0];
        assert_eq!(e["title"], "✅ Your service My Site is up! ✅");
        assert_eq!(
            e["fields"][2],
            json!({"name": "Time (UTC)", "value": "2023-11-14 22:13:20"})
        );
        assert_eq!(e["fields"][3], json!({"name": "Ping", "value": "42 ms"}));
    }

    #[tokio::test]
    async fn up_with_downtime_and_vienna_time() {
        let m = mock(200, "{}").await;
        let ctx = NotifyContext {
            timezone: "Europe/Vienna".into(),
            last_down_time: chrono::DateTime::from_timestamp(1_700_000_000 - 3725, 0),
            ..up_ctx()
        };
        Discord
            .send(&cfg(json!({"discordWebhookUrl": m.url})), &ctx)
            .await
            .ok();
        let e = &posts(&m)[0].json()["embeds"][0];
        assert_eq!(
            e["fields"][2],
            json!({"name": "Went Offline", "value": "<t:1699996275:F>"})
        );
        assert_eq!(
            e["fields"][3],
            json!({"name": "Downtime Duration", "value": "1h 2m"})
        );
        assert_eq!(
            e["fields"][4],
            json!({"name": "Time (Europe/Vienna)", "value": "2023-11-14 23:13:20"})
        );
        assert_eq!(
            (format_duration(65), format_duration(0)),
            ("1m 5s".to_string(), "0s".to_string())
        );
    }

    #[tokio::test]
    async fn minimalist_and_custom() {
        let m = mock(200, "{}").await;
        let mut c = cfg(
            json!({"discordWebhookUrl": m.url, "discordMessageFormat": "minimalist", "disableUrl": true}),
        );
        Discord.send(&c, &down_ctx()).await.ok();
        Discord.send(&c, &test_ctx()).await.ok();
        c.insert("discordMessageFormat".into(), "custom".into());
        c.insert(
            "discordMessageTemplate".into(),
            " {{name}}: {{msg}} ".into(),
        );
        let mut up = up_ctx();
        up.base_url = Some("https://status.example/".into());
        Discord.send(&c, &up).await.ok();
        let p = posts(&m);
        assert_eq!(p[0].json()["content"], "🔴 My Site is down.");
        assert_eq!(p[1].json()["content"], "Test: Test message");
        assert_eq!(
            p[2].json()["content"],
            "My Site: [My Site] [✅ Up] beat msg"
        );
        // `{}` from the GET has no avatar -> the server's icon is set (none without a base URL)
        assert_eq!(p[2].json()["avatar_url"], "https://status.example/icon.png");
        assert!(p[1].json().get("avatar_url").is_none());
    }
    #[tokio::test]
    async fn forum_post_without_name_has_no_thread_name() {
        let m = mock(200, r#"{"avatar": "abc"}"#).await;
        let c =
            cfg(json!({"discordWebhookUrl": m.url, "discordChannelType": "createNewForumPost"}));
        Discord.send(&c, &down_ctx()).await.ok();
        Discord.send(&c, &test_ctx()).await.ok();
        let p = posts(&m);
        assert_eq!(p.len(), 2);
        for r in p {
            assert!(r.json().get("thread_name").is_none(), "{}", r.text());
        }
    }
}
