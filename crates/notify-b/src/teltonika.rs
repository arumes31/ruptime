//! Notification provider `Teltonika`. Upstream: server/notification-providers/teltonika.js
//! Only compatible with Teltonika RMS >= 7.14.0 devices.
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, axios_error, cfg_bool, cfg_str, json_body, send};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Teltonika;

fn show(v: &Value) -> String {
    v.as_str()
        .map(str::to_string)
        .unwrap_or_else(|| v.to_string())
}

#[async_trait]
impl Notifier for Teltonika {
    fn id(&self) -> &'static str {
        "Teltonika"
    }
    fn name(&self) -> &'static str {
        "Teltonika SMS Gateway"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::url("teltonikaUrl", "Your Teltonika device URL").required().placeholder("192.168.100.1").help(
                "This notification provider requires that your Teltonika device runs RMS version 7.14.0, or higher. URL should be specified as full origin, e.g. https://192.168.100.1, or http://teltonika.domain.com:8080.",
            ),
            Field::bool("teltonikaUnsafeTls", "Ignore certificate validation").help(
                "Turning off TLS certificate validation opens you up to on-path (man-in-the-middle) attacks, potentially leading to data leaks and systems take-over. Do not turn off certificate validation unless you accept this attack vector. We recomend using LetsEncrypt with automatic renewal.",
            ),
            Field::text("teltonikaUsername", "API username").required().help(
                "Recommendation: Create a separate account which is restricted to only sending SMS messages and enter its username here",
            ),
            Field::password("teltonikaPassword", "API password").required().help(
                "You can define the API user's password in your Teltonika router, e.g. https://192.168.100.1/system/admin/multiusers/users_configuration",
            ),
            Field::text("teltonikaModem", "Modem Id").required().help(
                "The id of the SMS modem, must be in the format 1-1. Refer to https://developers.teltonika-networks.com/reference/ for guidance.",
            ),
            Field::text("teltonikaPhoneNumber", "Phone number")
                .required()
                .help("The number must be in the international format +336xxxxxxxx, +496xxxxxxxx. Only one number is allowed."),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let raw = cfg_str(config, "teltonikaUrl");
        let Ok(passed) = url::Url::parse(&raw) else {
            anyhow::bail!("Invalid URL: {raw}");
        };
        let base = passed.origin().ascii_serialization();
        // the gateway accepts at most 160 characters
        let head: Vec<u16> = ctx.msg.encode_utf16().take(159).collect();
        let message = String::from_utf16_lossy(&head);

        // shortcut: self-signed devices need a dedicated client, which does not inherit ctx.http's proxy settings
        let http = if cfg_bool(config, "teltonikaUnsafeTls") {
            reqwest::Client::builder()
                .danger_accept_invalid_certs(true)
                .build()
                .map_err(|e| axios_error(&e))?
        } else {
            ctx.http.clone()
        };
        let post = |url: String, body: Value| {
            http.post(url)
                .header("cache-control", "no-cache")
                .header("accept", "application/json")
                .json(&body)
        };

        // access tokens expire after 5 minutes, so log in for every message
        let login = json!({"username": config.get("teltonikaUsername"), "password": config.get("teltonikaPassword")});
        let login = json_body(send(post(format!("{base}/api/login"), login)).await?).await?;
        if login["success"] != true {
            anyhow::bail!("Login failed: {}", show(&login["errors"]["error"]));
        }
        let sms = json!({"data": {
            "modem": config.get("teltonikaModem"),
            "number": config.get("teltonikaPhoneNumber"),
            "message": message,
        }});
        let token = show(&login["data"]["token"]);
        let req = post(format!("{base}/api/messages/actions/send"), sms)
            .header("authorization", format!("Bearer {token}"));
        let resp = json_body(send(req).await?).await?;
        if resp["success"] != true {
            // upstream passes the error detail as a second `Error()` argument, which JS ignores
            anyhow::bail!("Api returned: ");
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn invalid_url() {
        let e = Teltonika
            .send(&cfg(json!({"teltonikaUrl": "192.168.100.1"})), &ctx_test())
            .await
            .err();
        assert_eq!(
            e.map(|e| e.to_string()).as_deref(),
            Some("Invalid URL: 192.168.100.1")
        );
    }

    #[tokio::test]
    async fn login_then_send() {
        let m = mock(200, r#"{"success":true,"data":{"token":"tok"}}"#).await;
        let c = cfg(
            json!({"teltonikaUrl": format!("{}/ignored/path", m.url), "teltonikaUsername": "u",
            "teltonikaPassword": "p", "teltonikaModem": "1-1", "teltonikaPhoneNumber": "+33600"}),
        );
        assert_eq!(
            Teltonika.send(&c, &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.reqs();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/api/login"));
        assert_eq!(r[0].json(), json!({"username": "u", "password": "p"}));
        assert_eq!(r[0].header("cache-control"), "no-cache");
        assert_eq!(r[1].path(), "/api/messages/actions/send");
        assert_eq!(r[1].header("authorization"), "Bearer tok");
        assert_eq!(
            r[1].json(),
            json!({"data": {"modem": "1-1", "number": "+33600", "message": "[My Site] [🔴 Down] connection refused"}})
        );
    }

    #[tokio::test]
    async fn login_failure() {
        let m = mock(200, r#"{"success":false,"errors":{"error":"bad creds"}}"#).await;
        let c = cfg(json!({"teltonikaUrl": m.url}));
        let e = Teltonika
            .send(&c, &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("Login failed: bad creds"));
    }
}
