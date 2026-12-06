//! Notification provider `VK`. Upstream: server/notification-providers/vk.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_bool, cfg_str, json_body, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};

use crate::util::api;

pub struct Vk;

/// Upstream `Math.floor(Math.random() * 2147483647)`; VK only uses it for de-duplication.
fn random_id() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default(),
    );
    h.finish() % 2_147_483_647
}

#[async_trait]
impl Notifier for Vk {
    fn id(&self) -> &'static str {
        "VK"
    }
    fn name(&self) -> &'static str {
        "VK"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("vkAccessToken", "Access Token").required(),
            Field::text("vkApiVersion", "API Version").required().default_value("5.199").help(
                "VK API version used for requests. Leave the default unless you specifically need another VK API version for compatibility.",
            ),
            Field::text("vkPeerId", "Peer ID")
                .required()
                .help("Enter the target VK peer_id. This value is sent to the API as-is."),
            Field::bool("vkDontParseLinks", "Disable link snippets")
                .help("If enabled, VK will not generate link previews/snippets."),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let form = [
            ("access_token", cfg_str(config, "vkAccessToken")),
            ("v", cfg_str(config, "vkApiVersion")),
            ("peer_id", cfg_str(config, "vkPeerId")),
            ("message", ctx.msg.clone()),
            (
                "dont_parse_links",
                if cfg_bool(config, "vkDontParseLinks") {
                    "1"
                } else {
                    "0"
                }
                .into(),
            ),
            ("random_id", random_id().to_string()),
        ];
        let resp = send(
            ctx.http
                .post(api("https://api.vk.ru/method/messages.send"))
                .form(&form),
        )
        .await?;
        let data = json_body(resp).await?;
        if let Some(err) = data.get("error").filter(|e| !e.is_null()) {
            let field = |k: &str| match err.get(k) {
                Some(serde_json::Value::String(s)) => s.clone(),
                Some(v) => v.to_string(),
                None => "undefined".into(),
            };
            anyhow::bail!(
                "VK API returned error {}: {}",
                field("error_code"),
                field("error_msg")
            );
        }
        if data.get("response").is_none() {
            anyhow::bail!("Invalid VK API response");
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use serde_json::json;

    fn conf() -> JsonMap {
        cfg(
            json!({"vkAccessToken": "tok", "vkApiVersion": "5.199", "vkPeerId": "42", "vkDontParseLinks": true}),
        )
    }

    #[tokio::test]
    async fn sends_message() {
        let m = mock(200, r#"{"response": 5}"#).await;
        assert_eq!(
            Vk.send(&conf(), &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!(
            (r.method.as_str(), r.path()),
            ("POST", "/method/messages.send")
        );
        assert_eq!(
            r.header("content-type"),
            "application/x-www-form-urlencoded"
        );
        let f = r.form();
        let keys: Vec<&str> = f.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            [
                "access_token",
                "v",
                "peer_id",
                "message",
                "dont_parse_links",
                "random_id"
            ]
        );
        assert_eq!(f[3].1, "[My Site] [🔴 Down] connection refused");
        assert_eq!(f[4].1, "1");
        assert!(f[5].1.parse::<u64>().is_ok_and(|n| n < 2_147_483_647));
    }

    #[tokio::test]
    async fn api_error() {
        let _m = mock(
            200,
            r#"{"error": {"error_code": 5, "error_msg": "User authorization failed"}}"#,
        )
        .await;
        let e = Vk
            .send(&conf(), &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some("VK API returned error 5: User authorization failed")
        );
    }

    #[tokio::test]
    async fn invalid_response() {
        let _m = mock(200, "{}").await;
        let e = Vk
            .send(&conf(), &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("Invalid VK API response"));
    }
}
