//! Notification provider `AliyunSMS`. Upstream: server/notification-providers/aliyun-sms.js
use base64::Engine as _;
use hmac::{Hmac, KeyInit, Mac};
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_bool, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct AliyunSms;

const BASE: &str = "https://dysmsapi.aliyuncs.com";

/// RFC 3986 encoding: everything except `A-Za-z0-9-_.~` (what upstream's escaped encodeURIComponent and qs produce).
fn enc(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Upstream `sign`: HMAC-SHA1 over the sorted, encoded query.
fn sign(params: &[(&str, String)], secret: &str) -> anyhow::Result<String> {
    let mut sorted: Vec<_> = params.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let query: Vec<String> = sorted
        .iter()
        .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
        .collect();
    let to_sign = format!("POST&{}&{}", enc("/"), enc(&query.join("&")));
    let mut mac = Hmac::<sha1::Sha1>::new_from_slice(format!("{secret}&").as_bytes())?;
    mac.update(to_sign.as_bytes());
    Ok(base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes()))
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

fn run(c: &[char], i: usize, f: impl Fn(char) -> bool) -> usize {
    c[i..].iter().take_while(|&&x| f(x)).count()
}

/// Optional `:<digits>` port at `j` that ends on a word boundary; returns the end index.
fn port_end(c: &[char], j: usize) -> usize {
    if c.get(j) == Some(&':') {
        let n = run(c, j + 1, |x| x.is_ascii_digit());
        if n > 0 && !c.get(j + 1 + n).is_some_and(|&x| is_word(x)) {
            return j + 1 + n;
        }
    }
    j
}

fn boundary_start(c: &[char], i: usize) -> bool {
    is_word(c[i]) && (i == 0 || !is_word(c[i - 1]))
}

/// `(?:https?|ftp|ws|wss):\/\/[^\s]+` (case-insensitive)
fn match_url(c: &[char], i: usize) -> Option<usize> {
    let rest: String = c[i..c.len().min(i + 8)]
        .iter()
        .collect::<String>()
        .to_ascii_lowercase();
    let scheme = ["https://", "http://", "ftp://", "wss://", "ws://"]
        .iter()
        .find(|s| rest.starts_with(**s))?;
    let j = i + scheme.len();
    let n = run(c, j, |x| !x.is_whitespace());
    (n > 0).then_some(j + n)
}

/// `\b(?:\d{1,3}\.){3}\d{1,3}(?::\d+)?\b`
fn match_ipv4(c: &[char], i: usize) -> Option<usize> {
    if !boundary_start(c, i) {
        return None;
    }
    let mut j = i;
    for _ in 0..3 {
        let n = run(c, j, |x| x.is_ascii_digit());
        if !(1..=3).contains(&n) || c.get(j + n) != Some(&'.') {
            return None;
        }
        j += n + 1;
    }
    let n = run(c, j, |x| x.is_ascii_digit());
    if !(1..=3).contains(&n) {
        return None;
    }
    j += n;
    let p = port_end(c, j);
    if p > j {
        return Some(p);
    }
    (!c.get(j).is_some_and(|&x| is_word(x))).then_some(j)
}

/// `\[?(?:[0-9a-fA-F]{1,4}:){7}[0-9a-fA-F]{1,4}\]?(?::\d+)?`
fn match_ipv6(c: &[char], i: usize) -> Option<usize> {
    let mut j = i + usize::from(c[i] == '[');
    for _ in 0..7 {
        let n = run(c, j, |x| x.is_ascii_hexdigit());
        if !(1..=4).contains(&n) || c.get(j + n) != Some(&':') {
            return None;
        }
        j += n + 1;
    }
    let n = run(c, j, |x| x.is_ascii_hexdigit()).min(4);
    if n == 0 {
        return None;
    }
    j += n;
    if c.get(j) == Some(&']') {
        j += 1;
    }
    if c.get(j) == Some(&':') {
        j += 1 + run(c, j + 1, |x| x.is_ascii_digit());
        if c[j - 1] == ':' {
            j -= 1;
        }
    }
    Some(j)
}

/// `\b(?:[a-zA-Z0-9](?:[a-zA-Z0-9-]{0,61}[a-zA-Z0-9])?\.)+[a-zA-Z]{2,}(?::\d+)?\b`
fn match_domain(c: &[char], i: usize) -> Option<usize> {
    if !boundary_start(c, i) {
        return None;
    }
    let mut label_ends = vec![];
    let mut j = i;
    loop {
        let n = run(c, j, |x| x.is_ascii_alphanumeric() || x == '-');
        if n == 0 || n > 63 || c.get(j + n) != Some(&'.') || c[j] == '-' || c[j + n - 1] == '-' {
            break;
        }
        j += n + 1;
        label_ends.push(j);
    }
    label_ends.iter().rev().find_map(|&t| {
        let n = run(c, t, |x| x.is_ascii_alphabetic());
        if n < 2 || c.get(t + n).is_some_and(|&x| is_word(x)) {
            return None;
        }
        Some(port_end(c, t + n))
    })
}

fn replace_all(s: &str, m: fn(&[char], usize) -> Option<usize>, rep: &str) -> String {
    let c: Vec<char> = s.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < c.len() {
        match m(&c, i) {
            Some(end) if end > i => {
                out.push_str(rep);
                i = end;
            }
            _ => {
                out.push(c[i]);
                i += 1;
            }
        }
    }
    out
}

/// Upstream `removeIpAndDomain`. Its final CIDR step can never match after the IPv4 step, so it is omitted.
fn remove_ip_and_domain(msg: &str) -> String {
    let s = replace_all(msg, match_url, "[URL]");
    let s = replace_all(&s, match_ipv4, "[IP]");
    let s = replace_all(&s, match_ipv6, "[IP]");
    replace_all(&s, match_domain, "[Domain]")
}

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let optional = cfg_bool(config, "optionalParameters");
    let mut body = match (&ctx.heartbeat, &ctx.monitor) {
        (Some(h), m) => json!({
            "name": m.as_ref().map(|m| m.name.clone()),
            "time": nu::heartbeat_json(h, ctx)["localDateTime"],
            "status": match h.status { Status::Down => json!("DOWN"), Status::Up => json!("UP"), s => json!(i16::from(s)) },
        }),
        (None, _) => json!({"name": "", "time": "", "status": ""}),
    };
    if optional {
        let msg = match &ctx.heartbeat {
            Some(h) if !h.msg.is_empty() => h.msg.as_str(),
            Some(_) => "N/A",
            None => ctx.msg.as_str(),
        };
        if let Value::Object(o) = &mut body {
            o.insert("msg".into(), remove_ip_and_domain(msg).into());
        }
    }
    let mut params: Vec<(&str, String)> = vec![
        ("PhoneNumbers", cfg_str(config, "phonenumber")),
        ("TemplateCode", cfg_str(config, "templateCode")),
        ("SignName", cfg_str(config, "signName")),
        ("TemplateParam", body.to_string()),
        ("AccessKeyId", cfg_str(config, "accessKeyId")),
        ("Format", "JSON".into()),
        ("SignatureMethod", "HMAC-SHA1".into()),
        ("SignatureVersion", "1.0".into()),
        ("SignatureNonce", rand::random::<f64>().to_string()),
        (
            "Timestamp",
            chrono::Utc::now()
                .format("%Y-%m-%dT%H:%M:%S%.3fZ")
                .to_string(),
        ),
        ("Action", "SendSms".into()),
        ("Version", "2017-05-25".into()),
    ];
    let signature = sign(&params, &cfg_str(config, "secretAccessKey"))?;
    params.push(("Signature", signature));
    let form: Vec<String> = params
        .iter()
        .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
        .collect();
    let req = ctx
        .http
        .post(format!("{base}/"))
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(form.join("&"));
    let data = nu::json_body(nu::send(req).await?).await?;
    match data.get("Message") {
        Some(Value::String(s)) if s == "OK" => Ok(nu::SENT.into()),
        Some(Value::String(s)) => anyhow::bail!("{s}"),
        _ => anyhow::bail!("undefined"),
    }
}

#[async_trait]
impl Notifier for AliyunSms {
    fn id(&self) -> &'static str {
        "AliyunSMS"
    }
    fn name(&self) -> &'static str {
        "AliyunSMS (阿里云短信服务)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("accessKeyId", "AccessKey ID").required(),
            Field::password("secretAccessKey", "AccessKey Secret").required(),
            Field::password("phonenumber", "PhoneNumbers").required(),
            Field::text("templateCode", "TemplateCode").required(),
            Field::text("signName", "SignName").required(),
            Field::bool("optionalParameters", "Optional Parameters").help(
                "Due to carrier restrictions, enable optional variables at the risk of non-delivery. \
                 The aliyun SMS template must contain parameters: ${name} ${time} ${status}; optional: ${msg}. \
                 Read more: https://help.aliyun.com/document_detail/101414.html",
            ),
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

    fn config() -> JsonMap {
        cfg(
            json!({"accessKeyId": "id", "secretAccessKey": "sec", "phonenumber": "138", "templateCode": "SMS_1",
            "signName": "ruptime", "optionalParameters": true}),
        )
    }

    #[tokio::test]
    async fn signed_request() {
        let m = mock(200, r#"{"Message":"OK","Code":"OK"}"#).await;
        for ctx in [test_ctx(), down_ctx()] {
            assert_eq!(
                send_to(&m.url, &config(), &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/"));
        assert_eq!(
            r[0].header("content-type"),
            "application/x-www-form-urlencoded"
        );
        let form = r[1].form();
        let get = |k: &str| {
            form.iter()
                .find(|(a, _)| a == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let tp: Value = serde_json::from_str(&get("TemplateParam")).unwrap_or_default();
        assert_eq!(
            tp,
            json!({"name": "My Site", "time": "2023-11-14 22:13:20", "status": "DOWN", "msg": "beat msg"})
        );
        assert_eq!(get("Action"), "SendSms");
        let params: Vec<(&str, String)> = form
            .iter()
            .filter(|(k, _)| k != "Signature")
            .map(|(k, v)| (k.as_str(), v.clone()))
            .collect();
        assert_eq!(get("Signature"), sign(&params, "sec").unwrap_or_default());
        let tp0: Value = serde_json::from_str(&r[0].form()[3].1).unwrap_or_default();
        assert_eq!(
            tp0,
            json!({"name": "", "time": "", "status": "", "msg": "Test message"})
        );
    }

    #[tokio::test]
    async fn api_error_message() {
        let m = mock(200, r#"{"Message":"invalid sign"}"#).await;
        let e = send_to(&m.url, &config(), &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("invalid sign"));
    }

    #[test]
    fn strips_addresses() {
        assert_eq!(
            remove_ip_and_domain("GET https://a.com/x failed"),
            "GET [URL] failed"
        );
        assert_eq!(
            remove_ip_and_domain("connect 10.0.0.1:443 refused"),
            "connect [IP] refused"
        );
        assert_eq!(
            remove_ip_and_domain("1.2.3.4/24 and 1234.1.1.1"),
            "[IP]/24 and 1234.1.1.1"
        );
        assert_eq!(
            remove_ip_and_domain("host sub.example.com:8080 down."),
            "host [Domain] down."
        );
        assert_eq!(
            remove_ip_and_domain("ip 2001:db8:0:0:0:0:0:1 x"),
            "ip [IP] x"
        );
        assert_eq!(
            remove_ip_and_domain("v1.2.3 a.com1 example.com.a1"),
            "v1.2.3 a.com1 [Domain].a1"
        );
        assert_eq!(enc("a b!*'()~"), "a%20b%21%2A%27%28%29~");
    }
    #[tokio::test]
    async fn time_is_local_to_the_server_timezone() {
        let m = mock(200, r#"{"Message":"OK","Code":"OK"}"#).await;
        let ctx = NotifyContext {
            timezone: "Europe/Vienna".into(),
            ..down_ctx()
        };
        send_to(&m.url, &config(), &ctx).await.ok();
        let form = m.one().form();
        let tp = form.iter().find(|(k, _)| k == "TemplateParam");
        let tp: Value = serde_json::from_str(&tp.map(|(_, v)| v.clone()).unwrap_or_default())
            .unwrap_or_default();
        assert_eq!(tp["time"], "2023-11-14 23:13:20");
    }
}
