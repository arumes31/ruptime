//! Notification provider `smsc`. Upstream: server/notification-providers/smsc.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_opt, cfg_str, json_body, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::Value;

use crate::util::api;

pub struct Smsc;

/// JavaScript `encodeURIComponent` (byte-wise over UTF-8).
fn encode_uri_component(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z'
            | b'a'..=b'z'
            | b'0'..=b'9'
            | b'-'
            | b'_'
            | b'.'
            | b'!'
            | b'~'
            | b'*'
            | b'\''
            | b'('
            | b')' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// JavaScript template interpolation of a JSON value (`undefined` when missing).
fn js(v: Option<&Value>) -> String {
    match v {
        None => "undefined".into(),
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
    }
}

#[async_trait]
impl Notifier for Smsc {
    fn id(&self) -> &'static str {
        "smsc"
    }
    fn name(&self) -> &'static str {
        "SMSC"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("smscLogin", "API Username").required(),
            Field::password("smscPassword", "API Key").required(),
            Field::text("smscToNumber", "Recipient Number").required(),
            Field::text("smscSenderName", "From Name/Number")
                .help("Leave blank to use a shared sender number."),
            Field::select(
                "smscTranslit",
                "smscTranslit",
                &[("0", "Default"), ("1", "Translit"), ("2", "MpaHc/Ium")],
            )
            .required(),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let ascii: String = ctx.msg.chars().filter(char::is_ascii).collect();
        let mut params = vec![
            "fmt=3".to_string(),
            // upstream concatenates these unencoded, which breaks on `&`, `#` or `+` in credentials/numbers
            format!("translit={}", cfg_str(config, "smscTranslit")),
            format!(
                "login={}",
                encode_uri_component(&cfg_str(config, "smscLogin"))
            ),
            format!(
                "psw={}",
                encode_uri_component(&cfg_str(config, "smscPassword"))
            ),
            format!(
                "phones={}",
                encode_uri_component(&cfg_str(config, "smscToNumber"))
            ),
            format!("mes={}", encode_uri_component(&ascii)),
        ];
        // upstream also sends `sender=undefined` for a never-set sender; we skip it like an empty one
        if let Some(sender) = cfg_opt(config, "smscSenderName") {
            params.push(format!("sender={}", encode_uri_component(&sender)));
        }
        let url = api(&format!(
            "https://smsc.kz/sys/send.php?{}",
            params.join("&")
        ));
        let req = ctx
            .http
            .get(url)
            .header("Content-Type", "application/json")
            .header("Accept", "text/json");
        let data = json_body(send(req).await?).await?;
        if data.get("id").is_none() {
            anyhow::bail!(
                "Something gone wrong. Api returned code {}: {}",
                js(data.get("error_code")),
                js(data.get("error"))
            );
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use serde_json::json;

    #[test]
    fn encodes_like_js() {
        assert_eq!(
            encode_uri_component("a b&c=d/(x)!*~'"),
            "a%20b%26c%3Dd%2F(x)!*~'"
        );
    }

    #[tokio::test]
    async fn sends_get() {
        let m = mock(200, r#"{"id":5,"cnt":1}"#).await;
        let c = cfg(
            json!({"smscLogin": "l", "smscPassword": "p", "smscToNumber": "77001", "smscTranslit": "0",
            "smscSenderName": "ruptime"}),
        );
        assert_eq!(Smsc.send(&c, &ctx_down()).await.ok().as_deref(), Some(SENT));
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("GET", "/sys/send.php"));
        assert_eq!(r.header("accept"), "text/json");
        assert_eq!(
            r.uri,
            "/sys/send.php?fmt=3&translit=0&login=l&psw=p&phones=77001&mes=%5BMy%20Site%5D%20%5B%20Down%5D%20connection%20refused&sender=ruptime"
        );
    }

    #[tokio::test]
    async fn api_error() {
        let _m = mock(200, r#"{"error":"bad login","error_code":2}"#).await;
        let e = Smsc
            .send(&cfg(json!({})), &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some("Something gone wrong. Api returned code 2: bad login")
        );
    }
}
