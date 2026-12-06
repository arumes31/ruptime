//! Notification provider `pushover`. Upstream: server/notification-providers/pushover.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_bool, cfg_opt, is_up, post_json};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::{api, copy_keys, local_time, monitor_url};

pub struct Pushover;

const SOUNDS: &[(&str, &str)] = &[
    ("pushover", "Pushover (default)"),
    ("bike", "Bike"),
    ("bugle", "Bugle"),
    ("cashregister", "Cash Register"),
    ("classical", "Classical"),
    ("cosmic", "Cosmic"),
    ("falling", "Falling"),
    ("gamelan", "Gamelan"),
    ("incoming", "Incoming"),
    ("intermission", "Intermission"),
    ("magic", "Magic"),
    ("mechanical", "Mechanical"),
    ("pianobar", "Piano Bar"),
    ("siren", "Siren"),
    ("spacealarm", "Space Alarm"),
    ("tugboat", "Tug Boat"),
    ("alien", "Alien Alarm (long)"),
    ("climb", "Climb (long)"),
    ("persistent", "Persistent (long)"),
    ("echo", "Pushover Echo (long)"),
    ("updown", "Up Down (long)"),
    ("vibrate", "Vibrate Only"),
    ("none", "None (silent)"),
];

#[async_trait]
impl Notifier for Pushover {
    fn id(&self) -> &'static str {
        "pushover"
    }
    fn name(&self) -> &'static str {
        "Pushover"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("pushoveruserkey", "User Key").required(),
            Field::password("pushoverapptoken", "Application Token").required(),
            Field::text("pushoverdevice", "Device")
                .help("If you want to send notifications to different devices, fill out Device field."),
            Field::text("pushovertitle", "Message Title"),
            Field::select("pushoverpriority", "Priority", &[("-2", "-2"), ("-1", "-1"), ("0", "0"), ("1", "1"), ("2", "2")])
                .help("Emergency priority (2) has default 30 second timeout between retries and will expire after 1 hour."),
            Field::select("pushoversounds", "Notification Sound - Down", SOUNDS),
            Field::select("pushoversounds_up", "Notification Sound - Up", SOUNDS),
            Field::number("pushoverttl", "Message TTL (Seconds)"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let url = api("https://api.pushover.net/1/messages.json");
        let mut data = JsonMap::new();
        data.insert("message".into(), json!(ctx.msg));
        copy_keys(
            &mut data,
            config,
            &[
                ("user", "pushoveruserkey"),
                ("token", "pushoverapptoken"),
                ("sound", "pushoversounds"),
                ("priority", "pushoverpriority"),
                ("title", "pushovertitle"),
            ],
        );
        data.insert("retry".into(), json!("30"));
        data.insert("expire".into(), json!("3600"));
        data.insert("html".into(), json!(1));
        if let Some(link) = monitor_url(ctx) {
            data.insert("url".into(), json!(link));
            data.insert("url_title".into(), json!("Link to Monitor"));
        }
        if cfg_bool(config, "pushoverdevice") {
            copy_keys(&mut data, config, &[("device", "pushoverdevice")]);
        }
        if cfg_bool(config, "pushoverttl") {
            copy_keys(&mut data, config, &[("ttl", "pushoverttl")]);
        }
        if let Some((tz, local)) = local_time(ctx) {
            if is_up(ctx)
                && let Some(up) = cfg_opt(config, "pushoversounds_up")
            {
                data.insert("sound".into(), json!(up));
            }
            data.insert(
                "message".into(),
                json!(format!("{}\n<b>Time ({tz})</b>: {local}", ctx.msg)),
            );
        }
        post_json(&ctx.http, &url, &Value::Object(data)).await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    fn conf() -> JsonMap {
        cfg(
            json!({"pushoveruserkey": "u", "pushoverapptoken": "t", "pushoversounds": "siren",
            "pushoversounds_up": "magic", "pushoverpriority": "1", "pushoverdevice": "phone"}),
        )
    }

    #[tokio::test]
    async fn test_message() {
        let m = mock(200, r#"{"status":1}"#).await;
        assert_eq!(
            Pushover.send(&conf(), &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/1/messages.json"));
        assert_eq!(r.header("content-type"), "application/json");
        assert_eq!(
            r.json(),
            json!({"message": "ruptime Testing", "user": "u", "token": "t", "sound": "siren", "priority": "1",
                "retry": "30", "expire": "3600", "html": 1, "device": "phone"})
        );
    }

    #[tokio::test]
    async fn down_and_up() {
        let m = mock(200, "{}").await;
        Pushover.send(&conf(), &ctx_down()).await.ok();
        Pushover.send(&conf(), &ctx_up()).await.ok();
        let r = m.reqs();
        let (d, u) = (r[0].json(), r[1].json());
        assert_eq!(d["sound"], "siren");
        assert_eq!(
            d["message"],
            "[My Site] [🔴 Down] connection refused\n<b>Time (UTC)</b>: 2026-01-02 03:04:05"
        );
        assert_eq!(d["url"], "https://ruptime.example/dashboard/7");
        assert_eq!(d["url_title"], "Link to Monitor");
        assert_eq!(u["sound"], "magic");
    }

    #[tokio::test]
    async fn error_is_axios_style() {
        let _m = mock(400, r#"{"errors":["bad"]}"#).await;
        let e = Pushover
            .send(&conf(), &ctx_test())
            .await
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(e.starts_with("Request failed with status code 400"), "{e}");
    }
}
