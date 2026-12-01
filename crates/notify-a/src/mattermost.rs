//! Notification provider `mattermost`. Upstream: server/notification-providers/mattermost.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap, Status};
use kuma_plugin::notify_util::{self as nu, cfg_opt, cfg_str};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Mattermost;

#[async_trait]
impl Notifier for Mattermost {
    fn id(&self) -> &'static str {
        "mattermost"
    }
    fn name(&self) -> &'static str {
        "Mattermost"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("mattermostWebhookUrl", "Webhook URL").required(),
            Field::text("mattermostusername", "Username"),
            Field::text("mattermosticonurl", "Icon URL"),
            Field::text("mattermosticonemo", "Icon Emoji"),
            Field::text("mattermostchannel", "Channel Name"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let url = cfg_str(config, "mattermostWebhookUrl");
        let user_name =
            cfg_opt(config, "mattermostusername").unwrap_or_else(|| "Uptime Kuma".into());
        let channel = match config.get("mattermostchannel") {
            Some(Value::String(s)) => Some(s.to_lowercase()),
            _ => None,
        };
        // No heartbeat: non monitoring notification (certificate warning) or testing.
        // Upstream omits the channel here, so these land in the webhook's default channel; we honour it.
        let Some(h) = &ctx.heartbeat else {
            let mut data = json!({"username": user_name, "text": ctx.msg});
            if let Some(c) = channel.as_ref().filter(|c| !c.is_empty()) {
                data["channel"] = c.clone().into();
            }
            nu::post_json(&ctx.http, &url, &data).await?;
            return Ok(nu::SENT.into());
        };
        let hb = nu::heartbeat_json(h, ctx);
        let icon_emoji = match config.get("mattermosticonemo") {
            Some(Value::String(s)) if !s.is_empty() => Some(s.clone()),
            _ => None,
        };
        let (mut online, mut offline) = (None, None);
        if let Some(e) = &icon_emoji {
            let parts: Vec<&str> = e.split(' ').collect();
            if parts.len() >= 2 {
                online = Some(parts[0].to_string()).filter(|s| !s.is_empty());
                offline = Some(parts[1].to_string()).filter(|s| !s.is_empty());
            }
        }
        let (icon, status_field, status_text, color) = match h.status {
            Status::Down => (
                offline.or(icon_emoji),
                json!({"short": false, "title": "Error", "value": hb["msg"]}),
                "down.",
                "#FF0000",
            ),
            Status::Up => {
                let ping = h.ping.map_or("null".to_string(), |p| p.to_string());
                (
                    online.or(icon_emoji),
                    json!({"short": false, "title": "Ping", "value": format!("{ping}ms")}),
                    "up!",
                    "#32CD32",
                )
            }
            _ => (
                icon_emoji,
                json!({"short": false, "title": "Error", "value": hb["msg"]}),
                "unknown",
                "#000000",
            ),
        };
        let m = ctx.monitor.as_ref();
        let name = m.map(|m| m.name.clone()).unwrap_or_default();
        let path_name = m
            .and_then(|m| m.path_name.clone())
            .unwrap_or_else(|| name.clone());
        let mut data = JsonMap::new();
        data.insert("username".into(), format!("{name} {user_name}").into());
        // undefined values are dropped by JSON.stringify
        if let Some(c) = channel {
            data.insert("channel".into(), c.into());
        }
        if let Some(i) = icon {
            data.insert("icon_emoji".into(), i.into());
        }
        if let Some(u) = config.get("mattermosticonurl").filter(|v| !v.is_null()) {
            data.insert("icon_url".into(), u.clone());
        }
        let mut attachment = json!({
            "fallback": format!("Your {path_name} service went {status_text}"),
            "color": color,
            "title": format!("{path_name} service went {status_text}"),
        });
        if let Some(u) = m.and_then(|m| m.url.clone()) {
            attachment["title_link"] = u.into();
        }
        attachment["fields"] = json!([
            status_field,
            {"short": true, "title": format!("Time ({})", hb["timezone"].as_str().unwrap_or_default()), "value": hb["localDateTime"]},
        ]);
        data.insert("attachments".into(), json!([attachment]));
        nu::post_json(&ctx.http, &url, &Value::Object(data)).await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn test_message() {
        let m = mock(200, "ok").await;
        let c = cfg(json!({"mattermostWebhookUrl": format!("{}/hooks/x", m.url)}));
        assert_eq!(
            Mattermost.send(&c, &test_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/hooks/x"));
        assert_eq!(
            r.json(),
            json!({"username": "Uptime Kuma", "text": "Test message"})
        );
    }

    #[tokio::test]
    async fn down_and_up() {
        let m = mock(200, "ok").await;
        let c = cfg(
            json!({"mattermostWebhookUrl": m.url, "mattermostusername": "Bot", "mattermostchannel": "Alerts",
            "mattermosticonemo": ":up: :down:", "mattermosticonurl": "https://i.test/x.png"}),
        );
        Mattermost.send(&c, &down_ctx()).await.ok();
        Mattermost.send(&c, &up_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(
            r[0].json(),
            json!({
                "username": "My Site Bot", "channel": "alerts", "icon_emoji": ":down:", "icon_url": "https://i.test/x.png",
                "attachments": [{
                    "fallback": "Your My Site service went down.", "color": "#FF0000", "title": "My Site service went down.",
                    "title_link": "https://example.com",
                    "fields": [{"short": false, "title": "Error", "value": "beat msg"},
                               {"short": true, "title": "Time (UTC)", "value": "2023-11-14 22:13:20"}],
                }],
            })
        );
        let up = r[1].json();
        assert_eq!(up["icon_emoji"], ":up:");
        assert_eq!(up["attachments"][0]["color"], "#32CD32");
        assert_eq!(
            up["attachments"][0]["fields"][0],
            json!({"short": false, "title": "Ping", "value": "42ms"})
        );
        Mattermost.send(&c, &test_ctx()).await.ok();
        assert_eq!(
            m.requests()[2].json(),
            json!({"username": "Bot", "text": "Test message", "channel": "alerts"})
        );
    }
}
