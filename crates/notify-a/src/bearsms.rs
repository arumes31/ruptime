//! Notification provider `bearsms`. Upstream: server/notification-providers/bearsms.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::Value;

pub struct Bearsms;

const BASE: &str = "https://app.bearsms.com";

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    // BearSMS rejects messages containing emoji (astral characters) with error 200
    let clean = ctx.msg.replace("🔴 ", "").replace("✅ ", "");
    let mut params = vec![
        ("app", "ws".to_string()),
        ("u", cfg_str(config, "bearsmsUsername")),
        ("h", cfg_str(config, "bearsmsHashKey")),
        ("op", "pv".into()),
        ("to", cfg_str(config, "bearsmsPhoneNumber")),
        ("msg", clean.clone()),
    ];
    if let Some(from) = cfg_opt(config, "bearsmsSenderId") {
        params.push(("from", from));
    }
    // Non-GSM text (e.g. Hebrew) must be flagged as unicode
    if !clean.is_ascii() {
        params.push(("unicode", "1".into()));
    }
    let data =
        nu::json_body(nu::send(ctx.http.get(format!("{base}/index.php")).query(&params)).await?)
            .await?;
    // BearSMS responds with HTTP 200 even on failure.
    let ok = data.get("data").and_then(Value::as_array).is_some_and(|r| {
        r.iter()
            .any(|r| r.get("status").and_then(Value::as_str) == Some("OK"))
    });
    let error_string = data
        .get("error_string")
        .filter(|e| !e.is_null() && *e != "" && *e != false);
    if data.get("status").and_then(Value::as_str) == Some("ERR") || error_string.is_some() || !ok {
        match error_string {
            Some(Value::String(s)) => anyhow::bail!("{s}"),
            Some(v) => anyhow::bail!("{v}"),
            None => anyhow::bail!("{data}"),
        }
    }
    Ok(nu::SENT.into())
}

#[async_trait]
impl Notifier for Bearsms {
    fn id(&self) -> &'static str {
        "bearsms"
    }
    fn name(&self) -> &'static str {
        "BearSMS (Israel)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("bearsmsUsername", "API Username").required(),
            Field::password("bearsmsHashKey", "Hash Key").required(),
            Field::text("bearsmsSenderId", "From Name/Number").help(
                "Optional sender ID shown to recipients (max 11 characters). It must be approved in your BearSMS account, otherwise the account's default sender is used.",
            ),
            Field::text("bearsmsPhoneNumber", "Recipient Number")
                .required()
                .placeholder("9725XXXXXXXX")
                .help("Recipient number with country code, without + or 00 (e.g. 9725XXXXXXXX)."),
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
            json!({"bearsmsUsername": "u", "bearsmsHashKey": "h", "bearsmsPhoneNumber": "9725", "bearsmsSenderId": "ruptime"}),
        )
    }

    #[tokio::test]
    async fn sends_get() {
        let m = mock(
            200,
            r#"{"data":[{"status":"OK","error":"0"}],"error_string":null}"#,
        )
        .await;
        for ctx in [test_ctx(), down_ctx()] {
            assert_eq!(
                send_to(&m.url, &c(), &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("GET", "/index.php"));
        let q = |s: &str| -> Vec<(String, String)> {
            [
                ("app", "ws"),
                ("u", "u"),
                ("h", "h"),
                ("op", "pv"),
                ("to", "9725"),
                ("msg", s),
                ("from", "ruptime"),
            ]
            .iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
        };
        assert_eq!(r[0].query(), q("Test message"));
        assert_eq!(r[1].query(), q("[My Site] [Down] beat msg"));
    }

    #[tokio::test]
    async fn unicode_and_errors() {
        let m = mock(
            200,
            r#"{"status":"ERR","error":"100","error_string":"authentication failed"}"#,
        )
        .await;
        let ctx = NotifyContext {
            msg: "שלום".into(),
            ..test_ctx()
        };
        let e = send_to(&m.url, &c(), &ctx)
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("authentication failed"));
        assert_eq!(
            m.one().query().last(),
            Some(&("unicode".to_string(), "1".to_string()))
        );
    }
}
