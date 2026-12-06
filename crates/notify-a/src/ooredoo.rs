//! Notification provider `Ooredoo`. Upstream: server/notification-providers/ooredoo.js
use base64::Engine;
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::Value;

pub struct Ooredoo;

const DEFAULT_URL: &str = "https://o-papi1-lb01.ooredoo.mv/bulk_sms/v2";
/// The bulk_sms/v2 gateway accepts at most this many recipients per request.
const MAX_RECIPIENTS_PER_REQUEST: usize = 20;

fn normalize_phone_number(n: &str) -> String {
    let n: String = n
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '+')
        .collect();
    // A bare 7-digit local number gets the Maldives (960) country code.
    if n.len() == 7 && n.bytes().all(|b| b.is_ascii_digit()) {
        return format!("960{n}");
    }
    n
}

#[async_trait]
impl Notifier for Ooredoo {
    fn id(&self) -> &'static str {
        "Ooredoo"
    }
    fn name(&self) -> &'static str {
        "Ooredoo (Maldives)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("ooredooUsername", "Username")
                .required()
                .help("The email address you use to sign in to the Ooredoo bulk SMS dashboard."),
            Field::password("ooredooAccessKey", "Access Key").required().help(
                "Found under \"API Access Key\" on your Ooredoo SMS dashboard. Paste it exactly as shown — it is base64-encoded automatically before sending.",
            ),
            Field::password("ooredooBearerToken", "Bearer Token")
                .required()
                .help("The token shown after \"Authorization: Bearer\" in the sample cURL command on your Ooredoo SMS dashboard."),
            Field::text("ooredooToNumber", "Recipient Number").required().help(
                "Enter one or more numbers separated by a comma or space. Local 7-digit numbers are automatically prefixed with 960.",
            ),
            Field::text("ooredooServerUrl", "API URL").placeholder(DEFAULT_URL),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let url = cfg_opt(config, "ooredooServerUrl").unwrap_or_else(|| DEFAULT_URL.into());
        // Users may enter recipients separated by comma, semicolon, space or newline.
        let to = cfg_str(config, "ooredooToNumber");
        let recipients: Vec<String> = to
            .split(|c: char| c.is_whitespace() || c == ',' || c == ';')
            .map(normalize_phone_number)
            .filter(|n| !n.is_empty())
            .collect();
        if recipients.is_empty() {
            anyhow::bail!("No valid recipient phone number was provided.");
        }
        let access_key =
            base64::engine::general_purpose::STANDARD.encode(cfg_str(config, "ooredooAccessKey"));
        for batch in recipients.chunks(MAX_RECIPIENTS_PER_REQUEST) {
            let form = [
                ("username", cfg_str(config, "ooredooUsername")),
                ("access_key", access_key.clone()),
                ("message", ctx.msg.clone()),
                ("batch", batch.join(" ")),
            ];
            let req = ctx
                .http
                .post(&url)
                .header(
                    "Authorization",
                    format!("Bearer {}", cfg_str(config, "ooredooBearerToken")),
                )
                .form(&form);
            let data = nu::json_body(nu::send(req).await?).await?;
            // HTTP 200 even on failure; "response_code" 0 means the batch was accepted.
            let code = data.get("response_code");
            let ok = match code {
                Some(Value::Number(n)) => n.as_f64() == Some(0.0),
                Some(Value::String(s)) => s.trim().parse::<f64>().ok() == Some(0.0),
                Some(Value::Null) => true,
                _ => false,
            };
            if !ok {
                let reason = match data
                    .get("response_message")
                    .and_then(Value::as_str)
                    .filter(|s| !s.is_empty())
                {
                    Some(m) => m.to_string(),
                    None => {
                        let code = match code {
                            Some(Value::String(s)) => s.clone(),
                            Some(v) => v.to_string(),
                            None => "undefined".into(),
                        };
                        format!("response_code={code}")
                    }
                };
                anyhow::bail!("Ooredoo rejected the message: {reason}");
            }
        }
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;
    use serde_json::json;

    #[test]
    fn normalizes_numbers() {
        assert_eq!(normalize_phone_number("+960 7771234"), "9607771234");
        assert_eq!(normalize_phone_number("7771234"), "9607771234");
        assert_eq!(normalize_phone_number(""), "");
    }

    #[tokio::test]
    async fn batches_and_form_body() {
        let m = mock(200, r#"{"response_code":0}"#).await;
        let numbers: Vec<String> = (0..21).map(|i| format!("77{i:05}")).collect();
        let c = cfg(
            json!({"ooredooServerUrl": format!("{}/bulk_sms/v2", m.url), "ooredooUsername": "u@x", "ooredooAccessKey": "key",
            "ooredooBearerToken": "bt", "ooredooToNumber": numbers.join(", ")}),
        );
        assert_eq!(
            Ooredoo.send(&c, &down_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        let r = m.requests();
        assert_eq!(r.len(), 2);
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/bulk_sms/v2")
        );
        assert_eq!(r[0].header("authorization"), "Bearer bt");
        assert_eq!(
            r[0].header("content-type"),
            "application/x-www-form-urlencoded"
        );
        let f = r[0].form();
        assert_eq!(f[0], ("username".into(), "u@x".into()));
        assert_eq!(f[1], ("access_key".into(), "a2V5".into()));
        assert_eq!(
            f[2],
            ("message".into(), "[My Site] [🔴 Down] beat msg".into())
        );
        assert_eq!(f[3].1.split(' ').count(), 20);
        assert_eq!(r[1].form()[3].1, "9607700020");
    }

    #[tokio::test]
    async fn rejected() {
        let m = mock(
            200,
            r#"{"response_code":"3","response_message":"bad token"}"#,
        )
        .await;
        let c = cfg(
            json!({"ooredooServerUrl": m.url, "ooredooToNumber": "7771234", "ooredooAccessKey": "k"}),
        );
        let e = Ooredoo
            .send(&c, &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some("Ooredoo rejected the message: bad token")
        );
        let none = Ooredoo
            .send(&cfg(json!({"ooredooToNumber": " , "})), &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            none.as_deref(),
            Some("No valid recipient phone number was provided.")
        );
    }
}
