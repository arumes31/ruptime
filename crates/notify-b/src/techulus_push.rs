//! Notification provider `PushByTechulus`. Upstream: server/notification-providers/techulus-push.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::notify_util::{SENT, cfg_bool, cfg_opt, cfg_str, post_json};
use kuma_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::{api, copy_keys};

pub struct TechulusPush;

const SOUNDS: &[(&str, &str)] = &[
    ("default", "Default"),
    ("arcade", "Arcade"),
    ("correct", "Correct"),
    ("fail", "Fail"),
    ("harp", "Harp"),
    ("reveal", "Reveal"),
    ("bubble", "Bubble"),
    ("doorbell", "Doorbell"),
    ("flute", "Flute"),
    ("money", "Money"),
    ("scifi", "Scifi"),
    ("clear", "Clear"),
    ("elevator", "Elevator"),
    ("guitar", "Guitar"),
    ("pop", "Pop"),
];

#[async_trait]
impl Notifier for TechulusPush {
    fn id(&self) -> &'static str {
        "PushByTechulus"
    }
    fn name(&self) -> &'static str {
        "Push by Techulus"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("pushAPIKey", "API Key").required().help("More info on: https://docs.push.techulus.com"),
            Field::text("pushTitle", "Title").default_value("Uptime-Kuma"),
            Field::text("pushChannel", "Notification Channel")
                .default_value("uptime-kuma")
                .help("Alphanumerical string and hyphens only"),
            Field::select("pushSound", "Sound", SOUNDS)
                .default_value("default")
                .help("Custom sound to override default notification sound"),
            Field::bool("pushTimeSensitive", "Time Sensitive (iOS Only)").default_value(true).help(
                "Time sensitive notifications will be delivered immediately, even if the device is in do not disturb mode.",
            ),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let mut data = JsonMap::new();
        data.insert(
            "title".into(),
            json!(cfg_opt(config, "pushTitle").unwrap_or_else(|| "Uptime-Kuma".into())),
        );
        data.insert("body".into(), json!(ctx.msg));
        let time_sensitive = match config.get("pushTimeSensitive") {
            None | Some(Value::Null) => json!(true),
            Some(v) => v.clone(),
        };
        data.insert("timeSensitive".into(), time_sensitive);
        if cfg_bool(config, "pushChannel") {
            copy_keys(&mut data, config, &[("channel", "pushChannel")]);
        }
        if cfg_bool(config, "pushSound") {
            copy_keys(&mut data, config, &[("sound", "pushSound")]);
        }
        let url = api(&format!(
            "https://push.techulus.com/api/v1/notify/{}",
            cfg_str(config, "pushAPIKey")
        ));
        post_json(&ctx.http, &url, &Value::Object(data)).await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn defaults_and_options() {
        let m = mock(200, "{}").await;
        assert_eq!(
            TechulusPush
                .send(&cfg(json!({"pushAPIKey": "k"})), &ctx_test())
                .await
                .ok()
                .as_deref(),
            Some(SENT)
        );
        let c = cfg(
            json!({"pushAPIKey": "k", "pushTitle": "T", "pushChannel": "ch", "pushSound": "pop", "pushTimeSensitive": false}),
        );
        TechulusPush.send(&c, &ctx_down()).await.ok();
        let r = m.reqs();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/api/v1/notify/k")
        );
        assert_eq!(
            r[0].json(),
            json!({"title": "Uptime-Kuma", "body": "Uptime Kuma Testing", "timeSensitive": true})
        );
        assert_eq!(
            r[1].json(),
            json!({"title": "T", "body": "[My Site] [🔴 Down] connection refused", "timeSensitive": false, "channel": "ch", "sound": "pop"})
        );
    }
}
