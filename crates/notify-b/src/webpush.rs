//! Notification provider `Webpush`. Upstream: server/notification-providers/Webpush.js (npm web-push).
//!
//! Server contract: upstream reads the VAPID key pair from the settings `webpushPublicVapidKey` /
//! `webpushPrivateVapidKey` (generated on first `getWebpushVapidPublicKey` request). Providers have no
//! settings access here, so the engine must inject both settings into the config map under the same
//! keys before calling `send`, and the server must expose a "get or generate VAPID public key" route
//! (use [`generate_vapid_keys`]) for the UI's subscribe button, which stores the browser's
//! `PushSubscription` JSON in config key `subscription`.
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, axios_error, cfg_opt};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};
use web_push_native::jwt_simple::algorithms::{ECDSAP256PublicKeyLike, ES256KeyPair};
use web_push_native::{Auth, WebPushBuilder, p256};

pub struct Webpush;

/// Contact sent in the VAPID claim (the project page, as upstream does with its own).
const SUBJECT: &str = "https://github.com/arumes31/ruptime";
/// npm web-push default TTL (4 weeks).
const TTL_SECS: &str = "2419200";

/// New VAPID key pair `(public, private)`, base64url like npm `webpush.generateVAPIDKeys()`.
pub fn generate_vapid_keys() -> (String, String) {
    let kp = ES256KeyPair::generate();
    let public = kp.public_key().public_key().to_bytes_uncompressed();
    (
        URL_SAFE_NO_PAD.encode(public),
        URL_SAFE_NO_PAD.encode(kp.to_bytes()),
    )
}

/// base64url with or without padding (browsers and npm web-push differ).
fn b64(s: &str) -> anyhow::Result<Vec<u8>> {
    Ok(URL_SAFE_NO_PAD.decode(s.trim().trim_end_matches('='))?)
}

fn builder(subscription: &Value) -> anyhow::Result<WebPushBuilder> {
    let field = |path: &str| {
        subscription
            .pointer(path)
            .and_then(Value::as_str)
            .ok_or_else(|| anyhow::anyhow!("Invalid subscription: missing {path}"))
    };
    let endpoint = field("/endpoint")?
        .parse()
        .map_err(|e| anyhow::anyhow!("Invalid subscription endpoint: {e}"))?;
    let p256dh = p256::PublicKey::from_sec1_bytes(&b64(field("/keys/p256dh")?)?)
        .map_err(|_| anyhow::anyhow!("Invalid subscription: bad p256dh key"))?;
    let auth = b64(field("/keys/auth")?)?;
    anyhow::ensure!(
        auth.len() == 16,
        "Invalid subscription: auth secret must be 16 bytes"
    );
    Ok(WebPushBuilder::new(
        endpoint,
        p256dh,
        Auth::try_from(auth.as_slice())?,
    ))
}

#[async_trait]
impl Notifier for Webpush {
    fn id(&self) -> &'static str {
        "Webpush"
    }
    fn name(&self) -> &'static str {
        "Webpush"
    }
    fn fields(&self) -> Vec<Field> {
        // The subscription comes from the browser's PushManager: the notification dialog's
        // "Subscribe this browser" button fills this field; pasting JSON still works.
        vec![Field::json("subscription", "Allow Notifications").required().help(
            "Web push only works with SSL (HTTPS) connections. For iOS devices, webpage must be added to homescreen beforehand.",
        )]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let private = cfg_opt(config, "webpushPrivateVapidKey")
            .ok_or_else(|| anyhow::anyhow!("No VAPID keys set. Open the Webpush notification settings and allow notifications first."))?;
        let kp = ES256KeyPair::from_bytes(&b64(&private)?)
            .map_err(|e| anyhow::anyhow!("Invalid VAPID private key: {e}"))?;
        let subscription = match config.get("subscription") {
            Some(Value::String(s)) => serde_json::from_str(s)?,
            Some(v) => v.clone(),
            None => Value::Null,
        };
        let data = json!({"title": "ruptime", "body": ctx.msg}).to_string();
        let req = builder(&subscription)?
            .with_vapid(&kp, SUBJECT)
            .build(data)
            .map_err(|e| anyhow::anyhow!("{e}"))?;

        let (parts, body) = req.into_parts();
        let mut headers = parts.headers;
        headers.insert("ttl", reqwest::header::HeaderValue::from_static(TTL_SECS));
        let resp = ctx
            .http
            .post(parts.uri.to_string())
            .headers(headers)
            .body(body)
            .send()
            .await
            .map_err(|e| axios_error(&e))?;
        if !resp.status().is_success() {
            // npm web-push: WebPushError("Received unexpected response code"); status and body added for diagnosis
            let status = resp.status().as_u16();
            let text = resp.text().await.unwrap_or_default();
            anyhow::bail!("Received unexpected response code (HTTP {status}) {text}");
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use web_push_native::p256::elliptic_curve::sec1::ToSec1Point;

    #[tokio::test]
    async fn sends_encrypted_payload_with_vapid() {
        let m = mock(201, "").await;
        // browser side: subscription key pair + auth secret
        let ua_secret = p256::SecretKey::from_slice(&[7u8; 32]).expect("secret");
        let auth = [9u8; 16];
        let sub = json!({
            "endpoint": format!("{}/push/abc", m.url),
            "expirationTime": null,
            "keys": {
                "p256dh": URL_SAFE_NO_PAD.encode(ua_secret.public_key().to_sec1_point(false).as_bytes()),
                "auth": URL_SAFE_NO_PAD.encode(auth),
            }
        });
        let (public, private) = generate_vapid_keys();
        let c = cfg(
            json!({"subscription": sub, "webpushPublicVapidKey": public, "webpushPrivateVapidKey": private}),
        );
        assert_eq!(
            Webpush
                .send(&c, &ctx_down())
                .await
                .map_err(|e| e.to_string())
                .as_deref(),
            Ok(SENT)
        );

        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/push/abc"));
        assert_eq!(r.header("content-encoding"), "aes128gcm");
        assert_eq!(r.header("ttl"), TTL_SECS);
        assert!(
            r.header("authorization").starts_with("vapid t="),
            "{}",
            r.header("authorization")
        );
        assert!(r.header("authorization").contains(&format!("k={public}")));
        let plain = web_push_native::decrypt(
            r.body.to_vec(),
            &ua_secret,
            &Auth::try_from(auth.as_slice()).expect("auth"),
        )
        .expect("decrypt");
        let body: Value = serde_json::from_slice(&plain).expect("json");
        assert_eq!(
            body,
            json!({"title": "ruptime", "body": "[My Site] [🔴 Down] connection refused"})
        );
    }

    #[tokio::test]
    async fn errors() {
        let c = cfg(json!({"subscription": {}}));
        let e = Webpush
            .send(&c, &ctx_test())
            .await
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(e.starts_with("No VAPID keys set"), "{e}");
        let (_, private) = generate_vapid_keys();
        let c = cfg(
            json!({"subscription": {"endpoint": "http://127.0.0.1:9/"}, "webpushPrivateVapidKey": private}),
        );
        let e = Webpush
            .send(&c, &ctx_test())
            .await
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert_eq!(e, "Invalid subscription: missing /keys/p256dh");
    }

    #[tokio::test]
    async fn gone_subscription() {
        let m = mock(410, "gone").await;
        let ua_secret = p256::SecretKey::from_slice(&[7u8; 32]).expect("secret");
        let sub = json!({"endpoint": format!("{}/p", m.url), "keys": {
            "p256dh": URL_SAFE_NO_PAD.encode(ua_secret.public_key().to_sec1_point(false).as_bytes()),
            "auth": URL_SAFE_NO_PAD.encode([1u8; 16])}});
        let (_, private) = generate_vapid_keys();
        let c = cfg(json!({"subscription": sub, "webpushPrivateVapidKey": private}));
        let e = Webpush
            .send(&c, &ctx_test())
            .await
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert_eq!(e, "Received unexpected response code (HTTP 410) gone");
    }
}
