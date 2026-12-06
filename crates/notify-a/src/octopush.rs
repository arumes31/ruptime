//! Notification provider `octopush`. Upstream: server/notification-providers/octopush.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Octopush;

const URL_V2: &str = "https://api.octopush.com/v1/public/sms-campaign/send";
const URL_V1: &str = "https://www.octopush-dm.com/api/sms/json";

/// Octopush does not support non-ASCII characters.
fn ascii(msg: &str) -> String {
    msg.chars().filter(char::is_ascii).collect()
}

#[async_trait]
impl Notifier for Octopush {
    fn id(&self) -> &'static str {
        "octopush"
    }
    fn name(&self) -> &'static str {
        "Octopush"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::select(
                "octopushVersion",
                "Octopush API Version",
                &[
                    ("2", "Octopush (endpoint: api.octopush.com)"),
                    ("1", "Legacy Octopush-DM (endpoint: www.octopush-dm.com)"),
                ],
            )
            .default_value("2"),
            Field::password(
                "octopushAPIKey",
                "\"API key\" from HTTP API credentials in control panel",
            )
            .required(),
            Field::text(
                "octopushLogin",
                "\"Login\" from HTTP API credentials in control panel",
            )
            .required(),
            Field::select(
                "octopushSMSType",
                "SMS Type",
                &[
                    ("sms_premium", "Premium (Fast - recommended for alerting)"),
                    (
                        "sms_low_cost",
                        "Low Cost (Slow - sometimes blocked by operator)",
                    ),
                ],
            ),
            Field::text(
                "octopushPhoneNumber",
                "Phone number (intl format, eg : +33612345678)",
            )
            .required(),
            Field::text(
                "octopushSenderName",
                "SMS Sender Name : 3-11 alphanumeric characters and space (a-zA-Z0-9)",
            ),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        send_to(URL_V2, URL_V1, config, ctx).await
    }
}

async fn send_to(
    url_v2: &str,
    url_v1: &str,
    config: &JsonMap,
    ctx: &NotifyContext,
) -> anyhow::Result<String> {
    match cfg_str(config, "octopushVersion").as_str() {
        "2" | "" => {
            let mut data = json!({
                "recipients": [{"phone_number": config.get("octopushPhoneNumber")}],
                "text": ascii(&ctx.msg),
                "purpose": "alert",
            });
            // unset values are left out (JSON.stringify drops undefined)
            for (k, key) in [
                ("type", "octopushSMSType"),
                ("sender", "octopushSenderName"),
            ] {
                if let Some(v) = config.get(key).filter(|v| !v.is_null()) {
                    data[k] = v.clone();
                }
            }
            let req = ctx
                .http
                .post(url_v2)
                .header("api-key", cfg_str(config, "octopushAPIKey"))
                .header("api-login", cfg_str(config, "octopushLogin"))
                .header("cache-control", "no-cache")
                .json(&data);
            nu::send(req).await?;
        }
        "1" => {
            // Old configs carry octopushDM* keys; the current form only has the shared keys (upstream reads
            // only the DM keys, so a v1 setup made in today's form sends empty credentials).
            let get = |dm: &str, shared: &str| {
                cfg_opt(config, dm).unwrap_or_else(|| cfg_str(config, shared))
            };
            let sms_type = if get("octopushDMSMSType", "octopushSMSType") == "sms_premium" {
                "FR"
            } else {
                "XXX"
            };
            let params = [
                ("user_login", get("octopushDMLogin", "octopushLogin")),
                ("api_key", get("octopushDMAPIKey", "octopushAPIKey")),
                (
                    "sms_recipients",
                    get("octopushDMPhoneNumber", "octopushPhoneNumber"),
                ),
                (
                    "sms_sender",
                    get("octopushDMSenderName", "octopushSenderName"),
                ),
                ("sms_type", sms_type.into()),
                ("transactional", "1".into()),
                ("sms_text", ascii(&ctx.msg)),
            ];
            let req = ctx
                .http
                .post(url_v1)
                .query(&params)
                .header("cache-control", "no-cache")
                .json(&json!({}));
            // V1 API returns 200 even on error so we must check the response data
            let data = nu::json_body(nu::send(req).await?).await?;
            if let Some(code) = data.get("error_code")
                && code != &Value::from("000")
            {
                anyhow::bail!("Octopush error {data}");
            }
        }
        _ => anyhow::bail!("Unknown Octopush version!"),
    }
    Ok(nu::SENT.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn v2_strips_non_ascii() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"octopushAPIKey": "k", "octopushLogin": "l", "octopushSMSType": "sms_premium",
            "octopushPhoneNumber": "+33600000000", "octopushSenderName": "ruptime"}),
        );
        assert_eq!(
            send_to(&m.url, "", &c, &down_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        send_to(&m.url, "", &c, &test_ctx()).await.ok();
        let r = m.requests();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/"));
        assert_eq!(
            (
                r[0].header("api-key").as_str(),
                r[0].header("api-login").as_str()
            ),
            ("k", "l")
        );
        assert_eq!(
            r[0].json(),
            json!({"recipients": [{"phone_number": "+33600000000"}], "text": "[My Site] [ Down] beat msg", "type": "sms_premium",
                "purpose": "alert", "sender": "ruptime"})
        );
        assert_eq!(r[1].json()["text"], "Test message");
    }

    #[tokio::test]
    async fn v1_query_params_and_error_code() {
        let ok = mock(200, r#"{"error_code":"000"}"#).await;
        let c = cfg(
            json!({"octopushVersion": "1", "octopushDMLogin": "u", "octopushDMAPIKey": "k", "octopushDMPhoneNumber": "+33",
            "octopushDMSenderName": "S", "octopushDMSMSType": "sms_premium"}),
        );
        assert_eq!(
            send_to("", &ok.url, &c, &up_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        let q = ok.one().query();
        assert!(q.contains(&("sms_type".into(), "FR".into())));
        assert!(q.contains(&("sms_text".into(), "[My Site] [ Up] beat msg".into())));
        assert!(q.contains(&("user_login".into(), "u".into())));
        let bad = mock(200, r#"{"error_code":"101"}"#).await;
        let e = send_to("", &bad.url, &c, &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        let shared = cfg(
            json!({"octopushVersion": "1", "octopushLogin": "sl", "octopushAPIKey": "sk", "octopushPhoneNumber": "+1",
            "octopushSMSType": "sms_low_cost"}),
        );
        send_to("", &ok.url, &shared, &test_ctx()).await.ok();
        let q = ok.requests()[1].query();
        assert!(
            q.contains(&("user_login".into(), "sl".into()))
                && q.contains(&("api_key".into(), "sk".into()))
        );
        assert!(
            q.contains(&("sms_recipients".into(), "+1".into()))
                && q.contains(&("sms_type".into(), "XXX".into()))
        );
        assert_eq!(e.as_deref(), Some(r#"Octopush error {"error_code":"101"}"#));
    }
    #[tokio::test]
    async fn v2_omits_unset_type_and_sender() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"octopushAPIKey": "k", "octopushLogin": "l", "octopushPhoneNumber": "+33600000000"}),
        );
        send_to(&m.url, "", &c, &test_ctx()).await.ok();
        assert_eq!(
            m.one().json(),
            json!({"recipients": [{"phone_number": "+33600000000"}], "text": "Test message", "purpose": "alert"})
        );
    }
}
