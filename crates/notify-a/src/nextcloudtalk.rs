//! Notification provider `nextcloudtalk`. Upstream: server/notification-providers/nextcloudtalk.js
use hmac::{KeyInit, Mac};
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_bool, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Nextcloudtalk;

fn sign(secret: &str, random: &str, msg: &str) -> anyhow::Result<String> {
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes())?;
    mac.update(format!("{random}{msg}").as_bytes());
    Ok(hex::encode(mac.finalize().into_bytes()))
}

#[async_trait]
impl Notifier for Nextcloudtalk {
    fn id(&self) -> &'static str {
        "nextcloudtalk"
    }
    fn name(&self) -> &'static str {
        "Nextcloud Talk"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("host", "Nextcloud host").required(),
            Field::text("conversationToken", "Conversation token").required(),
            Field::password("botSecret", "Bot secret").required().help(
                "Installing a Nextcloud Talk bot requires administrative access to the server.",
            ),
            Field::bool("sendSilentUp", "Send UP silently"),
            Field::bool("sendSilentDown", "Send DOWN silently"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        // See https://nextcloud-talk.readthedocs.io/en/latest/bots/#sending-a-chat-message
        let random = hex::encode(rand::random::<[u8; 32]>());
        let signature = sign(&cfg_str(config, "botSecret"), &random, &ctx.msg)?;
        let silent = (nu::is_up(ctx) && cfg_bool(config, "sendSilentUp"))
            || (nu::is_down(ctx) && cfg_bool(config, "sendSilentDown"));
        let url = format!(
            "{}/ocs/v2.php/apps/spreed/api/v1/bot/{}/message",
            cfg_str(config, "host"),
            cfg_str(config, "conversationToken")
        );
        let req = ctx
            .http
            .post(url)
            .header("X-Nextcloud-Talk-Bot-Random", &random)
            .header("X-Nextcloud-Talk-Bot-Signature", signature)
            .header("OCS-APIRequest", "true")
            .json(&json!({"message": ctx.msg, "silent": silent}));
        let res = nu::send(req).await?;
        if res.status().as_u16() == 201 {
            return Ok(nu::SENT.into());
        }
        anyhow::bail!("Nextcloud Talk Error {}", res.status().as_u16())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    fn config(url: &str) -> JsonMap {
        cfg(
            json!({"host": url, "conversationToken": "conv", "botSecret": "s3cret", "sendSilentUp": true}),
        )
    }

    #[tokio::test]
    async fn signed_message() {
        let m = mock(201, "").await;
        assert_eq!(
            Nextcloudtalk
                .send(&config(&m.url), &down_ctx())
                .await
                .ok()
                .as_deref(),
            Some("Sent Successfully.")
        );
        Nextcloudtalk.send(&config(&m.url), &up_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/ocs/v2.php/apps/spreed/api/v1/bot/conv/message")
        );
        assert_eq!(r[0].header("ocs-apirequest"), "true");
        let random = r[0].header("x-nextcloud-talk-bot-random");
        assert_eq!(random.len(), 64);
        assert_eq!(
            r[0].header("x-nextcloud-talk-bot-signature"),
            sign("s3cret", &random, "[My Site] [🔴 Down] beat msg").unwrap_or_default()
        );
        assert_eq!(
            r[0].json(),
            json!({"message": "[My Site] [🔴 Down] beat msg", "silent": false})
        );
        assert_eq!(r[1].json()["silent"], true);
    }

    #[tokio::test]
    async fn non_201_is_error() {
        let m = mock(200, "").await;
        let e = Nextcloudtalk
            .send(&config(&m.url), &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("Nextcloud Talk Error 200"));
    }
}
