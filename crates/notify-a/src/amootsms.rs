//! Notification provider `amootsms`. Upstream: server/notification-providers/amootsms.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_bool, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Amootsms;

const BASE: &str = "https://portal.amootsms.com";
const UNEXPECTED: &str = "Amoot SMS API returned an unexpected response.";

fn status_title(code: i64) -> &'static str {
    match code {
        -300 => "System_Disabled",
        -208 => "Token_NotAllowMethod",
        -207 => "Token_NotAllowIP",
        -204 => "Token_Expired",
        -203 => "Token_Disabled",
        -202 => "Token_Invalid",
        -201 => "Token_NotExists",
        -109 => "User_NotAllowHttp",
        -108 => "User_NotAllowMethod",
        -107 => "User_NotAllowIP",
        -106 => "User_NotAllowWebService",
        -105 => "User_WebServiceBanned",
        -104 => "User_Expired",
        -103 => "User_Disabled",
        -102 => "User_MobileNotVerified",
        -1 => "User_NotExists",
        0 => "Failed",
        1 => "Success",
        2 => "AccountIsDemo",
        4 => "CreditNotEnough",
        5 => "LineNumber_NotExist",
        6 => "BackupLineNumber_NotExist",
        7 => "Avanak_NotAvailable",
        10 => "UserName_Empty",
        11 => "Password_Empty",
        12 => "LineNumber_Empty",
        13 => "BackupLineNumber_Empty",
        14 => "SMSMessageText_Empty",
        15 => "AvanakMessageText_Empty",
        16 => "Mobile_Empty",
        17 => "Mobiles_Empty",
        18 => "Title_Empty",
        19 => "FirstNameOrLastName_Empty",
        20 => "URLAddress_Empty",
        100 => "UserNameOrPassword_Invalid",
        101 => "Mobile_Invalid",
        102 => "Mobiles_Invalid",
        103 => "Count_Invalid",
        104 => "FromRow_Invalid",
        105 => "FromDate_Invalid",
        106 => "FromDateTime_Invalid",
        107 => "ToDate_Invalid",
        108 => "ToDateTime_Invalid",
        109 => "FromDateIsAfterThanToDate",
        110 => "FromDateTimeIsAfterThanToDateTime",
        111 => "MessageID_Invalid",
        112 => "BulkID_Invalid",
        113 => "ContactID_Invalid",
        114 => "ContactGroupID_Invalid",
        115 => "CourseID_Invalid",
        116 => "CourseGroupID_Invalid",
        117 => "URLAddress_Duplicate",
        118 => "RelayMessageDeliveryID_Invalid",
        119 => "RelayRecieveMessageID_Invalid",
        120 => "Length_Invalid",
        121 => "Length_Exceeded",
        500 => "ServerError",
        _ => "UnknownError",
    }
}

/// JavaScript `Number(s)` serialized as JSON (NaN becomes null).
fn js_number(s: &str) -> Value {
    let t = s.trim();
    let n = if t.is_empty() {
        Some(0.0)
    } else {
        t.parse::<f64>().ok()
    };
    match n {
        Some(f) if f.fract() == 0.0 && f.abs() < 9e15 => json!(f as i64),
        Some(f) => json!(f),
        None => Value::Null,
    }
}

/// Checks `result.Status` like upstream; returns the result object.
fn check_status(result: Value) -> anyhow::Result<Value> {
    if !result.is_object() {
        anyhow::bail!(UNEXPECTED);
    }
    match result.get("Status") {
        Some(Value::String(s)) if !s.is_empty() && s != "Success" => {
            let err = match result
                .get("ErrorMessage")
                .and_then(Value::as_str)
                .filter(|e| !e.is_empty())
            {
                Some(e) => format!(": {e}"),
                None => String::new(),
            };
            anyhow::bail!("Amoot SMS API error: {s}{err}");
        }
        _ => Ok(result),
    }
}

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let mobiles: Vec<String> = cfg_str(config, "amootMobiles")
        .split(',')
        .map(str::trim)
        .filter(|m| !m.is_empty())
        .map(String::from)
        .collect();
    let token = cfg_opt(config, "amootApiToken")
        .ok_or_else(|| anyhow::anyhow!("Amoot SMS API token is required."))?;
    if mobiles.is_empty() {
        anyhow::bail!("At least one Amoot SMS recipient number is required.");
    }
    let use_pattern = cfg_bool(config, "amootUsePattern");
    let own_line = cfg_bool(config, "amootUseOwnLine");
    if use_pattern && !cfg_bool(config, "amootPatternCodeId") {
        anyhow::bail!("Amoot SMS Pattern Code ID is required.");
    }
    let line = cfg_str(config, "amootLineNumber");
    if (!use_pattern || own_line) && line.is_empty() {
        anyhow::bail!("Amoot SMS line number is required.");
    }
    let pattern = cfg_str(config, "amootPatternCodeId");

    if use_pattern {
        for mobile in &mobiles {
            let req = if own_line {
                let body = json!({
                    "Token": token, "LineNumber": line, "Mobile": mobile,
                    "PatternCodeID": js_number(&pattern), "PatternValues": ctx.msg,
                });
                ctx.http
                    .post(format!("{base}/rest/SendWithPatternOWN"))
                    .header("Authorization", format!("Bearer {token}"))
                    .json(&body)
            } else {
                let form = [
                    ("Token", token.as_str()),
                    ("Mobile", mobile),
                    ("PatternCodeID", &pattern),
                    ("PatternValues", &ctx.msg),
                ];
                ctx.http
                    .post(format!("{base}/rest/SendWithPattern"))
                    .header("Authorization", &token)
                    .form(&form)
            };
            check_status(nu::json_body(nu::send(req).await?).await?)?;
        }
        return Ok(nu::SENT.into());
    }

    // shortcut: Asia/Tehran as fixed UTC+03:30 (Iran dropped DST in 2022); use chrono-tz if that changes
    let tehran = chrono::FixedOffset::east_opt(3 * 3600 + 1800)
        .ok_or_else(|| anyhow::anyhow!("invalid offset"))?;
    let send_time = chrono::Utc::now()
        .with_timezone(&tehran)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let joined = mobiles.join(",");
    let form = [
        ("SendDateTime", send_time.as_str()),
        ("SMSMessageText", &ctx.msg),
        ("LineNumber", &line),
        ("Mobiles", &joined),
    ];
    let req = ctx
        .http
        .post(format!("{base}/rest/SendSimple"))
        .header("Authorization", &token)
        .form(&form);
    let result = check_status(nu::json_body(nu::send(req).await?).await?)?;
    let data = result
        .get("Data")
        .and_then(Value::as_array)
        .filter(|d| !d.is_empty())
        .ok_or_else(|| anyhow::anyhow!(UNEXPECTED))?;
    let failed = data.iter().find(|item| {
        let s = item.get("Status").unwrap_or(&Value::Null);
        !(s == &json!(1) || s == "1" || s == "Success")
    });
    if let Some(item) = failed {
        let raw = item.get("Status").cloned().unwrap_or(Value::Null);
        let num = match &raw {
            Value::Number(n) => n.as_f64(),
            Value::String(s) if s.trim().is_empty() => Some(0.0),
            Value::String(s) => s.trim().parse::<f64>().ok(),
            Value::Null => Some(0.0),
            Value::Bool(b) => Some(f64::from(u8::from(*b))),
            _ => None,
        };
        match num {
            Some(n) => anyhow::bail!(
                "Amoot SMS API error: {} ({n})",
                if n.fract() == 0.0 {
                    status_title(n as i64)
                } else {
                    "UnknownError"
                }
            ),
            None => anyhow::bail!(
                "Amoot SMS API error: {}",
                raw.as_str()
                    .map(String::from)
                    .unwrap_or_else(|| raw.to_string())
            ),
        }
    }
    Ok(nu::SENT.into())
}

#[async_trait]
impl Notifier for Amootsms {
    fn id(&self) -> &'static str {
        "amootsms"
    }
    fn name(&self) -> &'static str {
        "Amoot SMS"
    }
    fn fields(&self) -> Vec<Field> {
        let mut fields = vec![
            Field::password("amootApiToken", "API Token").required(),
            Field::text("amootMobiles", "Recipient Numbers")
                .required()
                .placeholder("9123456789,09987654321")
                .help("Enter one or more mobile numbers separated by commas."),
            Field::bool("amootUsePattern", "Use Pattern"),
            Field::number("amootPatternCodeId", "Pattern Code ID")
                .required()
                .show_when("amootUsePattern", &["true"])
                .placeholder("1234")
                .help("Enter the Pattern Code ID from your Amoot SMS panel. https://portal.amootsms.com/dev/PatternCode"),
            Field::bool("amootUseOwnLine", "Use Own Line for Pattern")
                .show_when("amootUsePattern", &["true"]),
        ];
        // upstream: shown when `!amootUsePattern || amootUseOwnLine`, i.e. two disjoint variants
        let line = Field::text("amootLineNumber", "Line Number")
            .required()
            .default_value("public")
            .help("Used for normal messages, and for pattern messages when \"Use Own Line for Pattern\" is on.");
        fields.push(line.clone().show_when("amootUsePattern", &["false", ""]));
        fields.push(
            line.show_when("amootUsePattern", &["true"])
                .and_when("amootUseOwnLine", &["true"]),
        );
        fields
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        send_to(BASE, config, ctx).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[test]
    fn line_number_shown_like_upstream() {
        // upstream: `!amootUsePattern || amootUseOwnLine`; the two variants never show together
        let shown = |pattern: Option<bool>, own: Option<bool>| {
            let val = |k: &str| {
                let v = if k == "amootUsePattern" { pattern } else { own };
                v.map(|b| b.to_string()).unwrap_or_default()
            };
            Amootsms
                .fields()
                .iter()
                .filter(|f| f.key == "amootLineNumber")
                .filter(|f| {
                    f.show_when
                        .iter()
                        .chain(&f.and_when)
                        .all(|c| c.values.contains(&val(&c.key)))
                })
                .count()
        };
        assert_eq!(shown(None, None), 1);
        assert_eq!(shown(Some(false), Some(true)), 1);
        assert_eq!(shown(Some(true), Some(false)), 0);
        assert_eq!(shown(Some(true), None), 0);
        assert_eq!(shown(Some(true), Some(true)), 1);
    }

    #[tokio::test]
    async fn send_simple() {
        let m = mock(200, r#"{"Status":"Success","Data":[{"Status":1}]}"#).await;
        let c = cfg(
            json!({"amootApiToken": "tok", "amootMobiles": "0912, 0913", "amootLineNumber": "public"}),
        );
        for ctx in [test_ctx(), down_ctx()] {
            assert_eq!(
                send_to(&m.url, &c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/rest/SendSimple")
        );
        assert_eq!(r[0].header("authorization"), "tok");
        assert_eq!(
            r[0].header("content-type"),
            "application/x-www-form-urlencoded"
        );
        let f = r[1].form();
        assert_eq!(f[0].0, "SendDateTime");
        assert_eq!(
            &f[1..],
            &[
                (
                    "SMSMessageText".to_string(),
                    "[My Site] [🔴 Down] beat msg".to_string()
                ),
                ("LineNumber".into(), "public".into()),
                ("Mobiles".into(), "0912,0913".into())
            ]
        );
    }

    #[tokio::test]
    async fn failed_item_and_status() {
        let m = mock(200, r#"{"Status":"Success","Data":[{"Status":"4"}]}"#).await;
        let c = cfg(
            json!({"amootApiToken": "tok", "amootMobiles": "0912", "amootLineNumber": "public"}),
        );
        let e = send_to(&m.url, &c, &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some("Amoot SMS API error: CreditNotEnough (4)")
        );
        let m = mock(200, r#"{"Status":"Token_Invalid","ErrorMessage":"bad"}"#).await;
        let e = send_to(&m.url, &c, &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some("Amoot SMS API error: Token_Invalid: bad")
        );
    }

    #[tokio::test]
    async fn patterns() {
        let m = mock(200, r#"{"Status":"Success"}"#).await;
        let c = cfg(
            json!({"amootApiToken": "tok", "amootMobiles": "0912", "amootUsePattern": true, "amootPatternCodeId": 77}),
        );
        send_to(&m.url, &c, &up_ctx()).await.ok();
        let mut own = c.clone();
        own.insert("amootUseOwnLine".into(), true.into());
        own.insert("amootLineNumber".into(), "5000".into());
        send_to(&m.url, &own, &up_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(r[0].path(), "/rest/SendWithPattern");
        assert_eq!(r[0].form()[2], ("PatternCodeID".into(), "77".into()));
        assert_eq!(
            (r[1].path(), r[1].header("authorization")),
            ("/rest/SendWithPatternOWN", "Bearer tok".into())
        );
        assert_eq!(
            r[1].json(),
            json!({"Token": "tok", "LineNumber": "5000", "Mobile": "0912", "PatternCodeID": 77, "PatternValues": "[My Site] [✅ Up] beat msg"})
        );
    }

    #[tokio::test]
    async fn validation() {
        let e = send_to(
            "http://127.0.0.1:1",
            &cfg(json!({"amootMobiles": "1"})),
            &test_ctx(),
        )
        .await
        .err()
        .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("Amoot SMS API token is required."));
    }
}
