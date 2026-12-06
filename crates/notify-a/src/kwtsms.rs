//! Notification provider `kwtsms`. Upstream: server/notification-providers/kwtsms.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

const BASE: &str = "https://www.kwtsms.com";
// The kwtSMS send API accepts at most this many numbers per request.
const MAX_NUMBERS_PER_REQUEST: usize = 200;

pub struct Kwtsms;

/// Numbers in international format (digits only, no + or 00), Arabic-Indic/Persian digits converted, unique.
fn parse_numbers(value: &str) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for part in value.split([',', ';', '\n']) {
        let digits: String = part
            .chars()
            .filter_map(|c| match c {
                '\u{0660}'..='\u{0669}' => char::from_digit(c as u32 - 0x0660, 10),
                '\u{06F0}'..='\u{06F9}' => char::from_digit(c as u32 - 0x06F0, 10),
                c if c.is_ascii_digit() => Some(c),
                _ => None,
            })
            .collect();
        let n = digits.strip_prefix("00").unwrap_or(&digits).to_string();
        if (7..=15).contains(&n.len()) && !out.contains(&n) {
            out.push(n);
        }
    }
    out
}

/// Characters upstream strips, by Unicode property.
fn stripped() -> &'static regex::Regex {
    static RE: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        #[expect(clippy::expect_used, reason = "constant pattern, covered by tests")]
        regex::Regex::new(
            r"[\p{Extended_Pictographic}\p{Emoji_Modifier}\p{Regional_Indicator}\p{Variation_Selector}\p{Cf}\x{20E3}]",
        )
        .expect("valid pattern")
    });
    &RE
}

/// Remove emoji and invisible characters (emoji would switch the SMS to 70-char Unicode pages).
fn clean_message(msg: &str) -> String {
    let s = stripped().replace_all(msg, "");
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        if c == '[' {
            // `\[[ \t]+` -> "["
            while chars.peek().is_some_and(|n| *n == ' ' || *n == '\t') {
                chars.next();
            }
        } else if c == ' ' || c == '\t' {
            // `[ \t]{2,}` -> " "
            if chars.peek().is_some_and(|n| *n == ' ' || *n == '\t') {
                out.pop();
                out.push(' ');
                while chars.peek().is_some_and(|n| *n == ' ' || *n == '\t') {
                    chars.next();
                }
            }
        }
    }
    out.trim().to_string()
}

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let numbers = parse_numbers(&cfg_str(config, "kwtsmsToNumber"));
    if numbers.is_empty() {
        anyhow::bail!("No valid recipient phone number was provided.");
    }
    let message = clean_message(&ctx.msg);
    if message.is_empty() {
        anyhow::bail!("The message is empty after cleaning.");
    }
    let url = format!("{base}/API/send/");
    for chunk in numbers.chunks(MAX_NUMBERS_PER_REQUEST) {
        let mut data = json!({
            "username": config.get("kwtsmsUsername"),
            "password": config.get("kwtsmsPassword"),
            "sender": cfg_opt(config, "kwtsmsSenderId").unwrap_or_else(|| "KWT-SMS".into()),
            "mobile": chunk.join(","),
            "message": message,
        });
        if nu::cfg_bool(config, "kwtsmsTestMode") {
            data["test"] = "1".into();
        }
        let resp = nu::send(
            ctx.http
                .post(&url)
                .header("Accept", "application/json")
                .json(&data),
        )
        .await?;
        let r = nu::json_body(resp).await?;
        // The API returns HTTP 200 for errors too; the outcome is in "result".
        if r["result"] != "OK" {
            let text = |v: &Value, d: &str| match v {
                Value::String(s) if !s.is_empty() => s.clone(),
                Value::Null | Value::Bool(false) => d.into(),
                Value::String(_) => d.into(),
                v => v.to_string(),
            };
            anyhow::bail!(
                "kwtSMS rejected the message: {} {}",
                text(&r["code"], "unknown"),
                text(&r["description"], "no description")
            );
        }
    }
    Ok(nu::SENT.into())
}

#[async_trait]
impl Notifier for Kwtsms {
    fn id(&self) -> &'static str {
        "kwtsms"
    }
    fn name(&self) -> &'static str {
        "kwtSMS (Kuwait)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("kwtsmsUsername", "API Username").required(),
            Field::password("kwtsmsPassword", "Password").required(),
            Field::text("kwtsmsSenderId", "Sender ID").placeholder("KWT-SMS"),
            Field::text("kwtsmsToNumber", "Recipient Number")
                .required()
                .placeholder("965XXXXXXXX"),
            Field::bool("kwtsmsTestMode", "Test mode"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        send_to(BASE, config, ctx).await
    }
}

// Port of upstream test-kwtsms.js
#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    const OK: &str =
        r#"{"result":"OK","msg-id":"abc","numbers":1,"points-charged":1,"balance-after":10}"#;

    fn config() -> JsonMap {
        cfg(
            json!({"kwtsmsUsername": "user", "kwtsmsPassword": "pass", "kwtsmsSenderId": "MY-SENDER",
            "kwtsmsToNumber": "+965 5000 0000, 0096550000001"}),
        )
    }
    fn msg(m: &str) -> NotifyContext {
        NotifyContext {
            msg: m.into(),
            ..test_ctx()
        }
    }

    #[tokio::test]
    async fn posts_json_with_normalized_numbers() {
        let m = mock(200, OK).await;
        let r = send_to(&m.url, &config(), &msg("[Shop] [🔴 Down] timeout")).await;
        assert_eq!(r.ok().as_deref(), Some("Sent Successfully."));
        let req = m.one();
        assert_eq!((req.method.as_str(), req.path()), ("POST", "/API/send/"));
        assert_eq!(req.header("content-type"), "application/json");
        assert_eq!(
            req.json(),
            json!({"username": "user", "password": "pass", "sender": "MY-SENDER", "mobile": "96550000000,96550000001",
                "message": "[Shop] [Down] timeout"})
        );
    }

    #[tokio::test]
    async fn test_mode_adds_test_1() {
        let m = mock(200, OK).await;
        let mut c = config();
        c.insert("kwtsmsTestMode".into(), true.into());
        send_to(&m.url, &c, &msg("Test")).await.ok();
        assert_eq!(m.one().json()["test"], "1");
    }

    #[tokio::test]
    async fn api_refusal_reports_code() {
        let m = mock(
            200,
            r#"{"result":"ERROR","code":"ERR003","description":"Authentication error"}"#,
        )
        .await;
        let e = send_to(&m.url, &config(), &msg("Test"))
            .await
            .err()
            .map(|e| e.to_string());
        assert!(
            e.unwrap_or_default()
                .contains("ERR003 Authentication error")
        );
    }

    #[tokio::test]
    async fn splits_over_200_numbers() {
        let m = mock(200, OK).await;
        let many: Vec<String> = (0..201u64).map(|i| (96550000000 + i).to_string()).collect();
        let mut c = config();
        c.insert("kwtsmsToNumber".into(), many.join(",").into());
        send_to(&m.url, &c, &msg("Test")).await.ok();
        let r = m.requests();
        assert_eq!(r.len(), 2);
        assert_eq!(
            r[0].json()["mobile"]
                .as_str()
                .unwrap_or_default()
                .split(',')
                .count(),
            200
        );
        assert_eq!(r[1].json()["mobile"], "96550000200");
    }

    #[test]
    fn parse_numbers_converts_digits_and_dedupes() {
        assert_eq!(
            parse_numbers("٩٦٥٥٠٠٠٠٠٠٠ ۹۶۵۵۰۰۰۰۰۰۰;96550000000\n12"),
            vec!["96550000000"]
        );
    }

    #[tokio::test]
    async fn no_valid_number() {
        let mut c = config();
        c.insert("kwtsmsToNumber".into(), "abc".into());
        let e = send_to("http://127.0.0.1:1", &c, &msg("Test"))
            .await
            .err()
            .map(|e| e.to_string());
        assert!(e.unwrap_or_default().contains("No valid recipient"));
    }

    #[test]
    fn clean_message_collapses_whitespace() {
        assert_eq!(clean_message("  [✅ Up]   a\u{200B}b  "), "[Up] ab");
    }
    #[test]
    fn clean_message_strips_by_unicode_property() {
        // emoji (with modifier, ZWJ, variation selector, keycap, flag) and format characters go
        assert_eq!(
            clean_message("a🔴b👍🏽c👨\u{200D}👩d❤\u{FE0F}e1\u{20E3}f🇦🇹g©h\u{00AD}i"),
            "abcde1fghi"
        );
        // symbols that are not Extended_Pictographic stay
        assert_eq!(clean_message("✓ ⏎ → € ± № x"), "✓ ⏎ → € ± № x");
    }
}
