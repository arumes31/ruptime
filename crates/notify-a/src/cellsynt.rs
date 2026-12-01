//! Notification provider `Cellsynt`. Upstream: server/notification-providers/cellsynt.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_bool, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};

pub struct Cellsynt;

const BASE: &str = "https://se-1.cellsynt.net";

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let params = [
        ("username", cfg_str(config, "cellsyntLogin")),
        ("password", cfg_str(config, "cellsyntPassword")),
        ("destination", cfg_str(config, "cellsyntDestination")),
        ("text", ctx.msg.chars().filter(char::is_ascii).collect()),
        ("originatortype", cfg_str(config, "cellsyntOriginatortype")),
        ("originator", cfg_str(config, "cellsyntOriginator")),
        (
            "allowconcat",
            if cfg_bool(config, "cellsyntAllowLongSMS") {
                "6"
            } else {
                "1"
            }
            .into(),
        ),
    ];
    let resp = nu::send(ctx.http.post(format!("{base}/sms.php")).query(&params)).await?;
    let text = resp.text().await.map_err(|e| nu::axios_error(&e))?;
    if text.contains("Error:") {
        anyhow::bail!("{}", text.replace("Error:", ""));
    }
    Ok(nu::SENT.into())
}

#[async_trait]
impl Notifier for Cellsynt {
    fn id(&self) -> &'static str {
        "Cellsynt"
    }
    fn name(&self) -> &'static str {
        "Cellsynt"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("cellsyntLogin", "Username").required(),
            Field::password("cellsyntPassword", "Password").required(),
            Field::select("cellsyntOriginatortype", "Originator type", &[("alpha", "Alphanumeric (recommended)"), ("numeric", "Telephone number")])
                .required()
                .default_value("alpha")
                .help("Alphanumeric: max 11 alphanumeric characters, recipients can not reply. Telephone number: max 15 digits in international format without leading 00, recipients can reply."),
            Field::text("cellsyntOriginator", "Originator")
                .required()
                .default_value("ruptime")
                .help("Visible on recipient's mobile phone as originator of the message. Allowed values and function depends on parameter originatortype."),
            Field::text("cellsyntDestination", "Destination").required().help(
                "Recipient's telephone number using international format with leading 00 followed by country code, e.g. 00447920110000 for the UK number 07920 110 000 (max 17 digits in total). Max 25000 comma separated recipients per HTTP request.",
            ),
            Field::bool("cellsyntAllowLongSMS", "Allow Long SMS").help("Split long messages into up to 6 parts. 153 x 6 = 918 characters."),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        send_to(BASE, config, ctx).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;
    use serde_json::json;

    fn c() -> JsonMap {
        cfg(
            json!({"cellsyntLogin": "u", "cellsyntPassword": "p", "cellsyntDestination": "0046", "cellsyntOriginatortype": "alpha",
            "cellsyntOriginator": "ruptime", "cellsyntAllowLongSMS": true}),
        )
    }

    #[tokio::test]
    async fn posts_query() {
        let m = mock(200, "OK: 123").await;
        for ctx in [test_ctx(), down_ctx()] {
            assert_eq!(
                send_to(&m.url, &c(), &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/sms.php"));
        let q = |t: &str| -> Vec<(String, String)> {
            [
                ("username", "u"),
                ("password", "p"),
                ("destination", "0046"),
                ("text", t),
                ("originatortype", "alpha"),
                ("originator", "ruptime"),
                ("allowconcat", "6"),
            ]
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
        };
        assert_eq!(r[0].query(), q("Test message"));
        assert_eq!(r[1].query(), q("[My Site] [ Down] beat msg"));
    }

    #[tokio::test]
    async fn api_error() {
        let m = mock(200, "Error: invalid destination").await;
        let e = send_to(&m.url, &c(), &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some(" invalid destination"));
    }
}
