//! Notification provider `matrix`. Upstream: server/notification-providers/matrix.js
use base64::Engine as _;
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

pub struct Matrix;

#[async_trait]
impl Notifier for Matrix {
    fn id(&self) -> &'static str {
        "matrix"
    }
    fn name(&self) -> &'static str {
        "Matrix"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text(
                "homeserverUrl",
                "Homeserver URL (with http(s):// and optionally port)",
            )
            .required(),
            Field::text("internalRoomId", "Internal Room ID").required(),
            Field::password("accessToken", "Access Token").required(),
            Field::bool("matrixUseTemplate", "Use custom message template"),
            Field::textarea("matrixTemplate", "Message Template")
                .required()
                .show_when("matrixUseTemplate", &["true"]),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        const SIZE: usize = 20;
        let mut bytes = [0u8; SIZE];
        rand::fill(&mut bytes);
        let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
        let txn_id = nu::encode_uri_component(&b64[..SIZE]);
        let room_id = nu::encode_uri_component(&cfg_str(config, "internalRoomId"));
        let body = if nu::cfg_bool(config, "matrixUseTemplate") {
            nu::render_template(&nu::cfg_template(config, "matrixTemplate")?, ctx)?
        } else {
            ctx.msg.clone()
        };
        let url = format!(
            "{}/_matrix/client/r0/rooms/{room_id}/send/m.room.message/{txn_id}",
            cfg_str(config, "homeserverUrl")
        );
        let req = ctx
            .http
            .put(url)
            .header(
                "Authorization",
                format!("Bearer {}", cfg_str(config, "accessToken")),
            )
            .json(&json!({"msgtype": "m.text", "body": body}));
        nu::send(req).await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn test_and_template() {
        let m = mock(200, r#"{"event_id":"$1"}"#).await;
        let mut c = cfg(
            json!({"homeserverUrl": m.url, "internalRoomId": "!room:example.org", "accessToken": "tok"}),
        );
        assert_eq!(
            Matrix.send(&c, &test_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        c.insert("matrixUseTemplate".into(), true.into());
        c.insert("matrixTemplate".into(), "{{ name }} is {{ status }}".into());
        assert_eq!(
            Matrix.send(&c, &down_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        let r = m.requests();
        assert_eq!(r[0].method, "PUT");
        let prefix = "/_matrix/client/r0/rooms/!room%3Aexample.org/send/m.room.message/";
        assert!(r[0].path().starts_with(prefix), "{}", r[0].path());
        assert!(r[0].path().len() > prefix.len());
        assert_eq!(r[0].header("authorization"), "Bearer tok");
        assert_eq!(
            r[0].json(),
            json!({"msgtype": "m.text", "body": "Test message"})
        );
        assert_eq!(r[1].json()["body"], "My Site is 🔴 Down");
    }
    #[tokio::test]
    async fn empty_template_is_an_error() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"homeserverUrl": m.url, "internalRoomId": "r", "accessToken": "t", "matrixUseTemplate": true}),
        );
        let e = Matrix.send(&c, &down_ctx()).await.err();
        assert_eq!(
            e.map(|e| e.to_string()).as_deref(),
            Some("The message template is empty")
        );
        assert!(m.requests().is_empty());
    }
}
