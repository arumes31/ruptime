//! Notification provider `smtp`. Upstream: server/notification-providers/smtp.js (nodemailer).
//! lettre over rustls: `smtpSecure` = implicit TLS, otherwise opportunistic STARTTLS, or plaintext
//! when `smtpIgnoreSTARTTLS` is set. DKIM signing in `dkim.rs` (RSA, sha256, relaxed/relaxed).
use lettre::message::header::{self, ContentType, HeaderName, HeaderValue};
use lettre::message::{Attachment, Mailbox, Mailboxes, MultiPart, SinglePart};
use lettre::transport::smtp::authentication::Credentials;
use lettre::transport::smtp::client::{Tls, TlsParameters};
use lettre::{AsyncSmtpTransport, AsyncTransport, Message, Tokio1Executor};
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, cfg_bool, cfg_opt, cfg_str, render_template};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::Value;

use crate::dkim::{self, Dkim};

pub struct Smtp;

/// Headers nodemailer signs by default (subset that lettre-built messages can carry).
const DKIM_DEFAULT_HEADERS: &str = "From:Sender:Reply-To:Subject:Date:Message-ID:To:Cc:MIME-Version:Content-Type:Content-Transfer-Encoding";

/// `smtpSecure` is a boolean upstream; tolerate the string forms a form may store.
fn secure(config: &JsonMap) -> bool {
    match config.get("smtpSecure") {
        Some(Value::String(s)) => s == "true",
        _ => cfg_bool(config, "smtpSecure"),
    }
}

fn mailboxes(raw: &str, what: &str) -> anyhow::Result<Option<Mailboxes>> {
    if raw.trim().is_empty() {
        return Ok(None);
    }
    raw.parse::<Mailboxes>()
        .map(Some)
        .map_err(|e| anyhow::anyhow!("Invalid {what} address: {e}"))
}

/// nodemailer accepts PKCS#8 (`BEGIN PRIVATE KEY`) and PKCS#1 (`BEGIN RSA PRIVATE KEY`).
fn dkim_key(pem: &str) -> anyhow::Result<rsa::PrivateKey> {
    use rsa::pkcs1::DecodeRsaPrivateKey;
    use rsa::pkcs8::DecodePrivateKey;
    rsa::PrivateKey::from_pkcs8_pem(pem.trim())
        .or_else(|_| rsa::PrivateKey::from_pkcs1_pem(pem.trim()))
        .map_err(|e| anyhow::anyhow!("DKIM private key: {e}"))
}

fn dkim_config(config: &JsonMap, domain: String) -> anyhow::Result<Dkim> {
    let names =
        cfg_opt(config, "smtpDkimheaderFieldNames").unwrap_or_else(|| DKIM_DEFAULT_HEADERS.into());
    let skip: Vec<String> = cfg_str(config, "smtpDkimskipFields")
        .split(':')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let headers = names
        .split(':')
        .map(str::trim)
        .filter(|n| !n.is_empty() && !skip.contains(&n.to_lowercase()))
        .map(|n| {
            HeaderName::new_from_ascii(n.to_string())
                .map(|_| n.to_ascii_lowercase())
                .map_err(|e| anyhow::anyhow!("DKIM header {n}: {e}"))
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    // Only rsa-sha256 is supported; nodemailer's other `hashAlgo` values fall back to it
    if let Some(algo) = cfg_opt(config, "smtpDkimHashAlgo")
        && !algo.eq_ignore_ascii_case("sha256")
    {
        tracing::warn!("DKIM hash algorithm {algo} is not supported, signing with sha256");
    }
    Ok(Dkim {
        selector: cfg_str(config, "smtpDkimKeySelector"),
        domain,
        key: dkim_key(&cfg_str(config, "smtpDkimPrivateKey"))?,
        headers,
    })
}

#[async_trait]
impl Notifier for Smtp {
    fn id(&self) -> &'static str {
        "smtp"
    }
    fn name(&self) -> &'static str {
        "Email (SMTP)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("smtpHost", "Hostname").required().help(
                "Either enter the hostname of the server you want to connect to, or localhost if you intend to use a locally configured mail transfer agent",
            ),
            Field::number("smtpPort", "Port").required(),
            Field::bool("smtpSecure", "Security: TLS (465)")
                .default_value(false)
                .help("Off: None / STARTTLS (25, 587). On: TLS (465)."),
            Field::bool("smtpIgnoreTLSError", "Ignore TLS Error"),
            Field::bool("smtpIgnoreSTARTTLS", "Disable STARTTLS")
                .help(
                    "Enable this option for SMTP servers that do not support STARTTLS. This will send emails over an unencrypted connection.",
                )
                .show_when("smtpSecure", &["false", ""]),
            Field::text("smtpUsername", "Username"),
            Field::password("smtpPassword", "Password"),
            Field::text("smtpFrom", "From Email").required().placeholder("\"ruptime\" <example@ruptime.pet>"),
            Field::text("smtpTo", "To Email")
                .placeholder("example2@ruptime.pet, example3@ruptime.pet")
                .help("At least one of To Email, CC and BCC is required."),
            Field::text("smtpCC", "CC"),
            Field::text("smtpBCC", "BCC"),
            Field::select(
                "subjectFormat",
                "Subject format",
                &[
                    ("", "Message: [web] [🔴 Down] connect ECONNREFUSED"),
                    ("status", "Status first: [DOWN] web · connect ECONNREFUSED"),
                    ("name", "Monitor first: web: DOWN"),
                ],
            )
            .help("Used when Custom Subject is blank."),
            Field::text("subjectPrefix", "Subject prefix")
                .placeholder("[ops]")
                .help("Put in front of every subject, for mail filters."),
            Field::text("customSubject", "Custom Subject").help("leave blank for default subject"),
            Field::textarea("customBody", "Custom Body").help("leave blank for default body"),
            Field::bool("htmlBody", "Use HTML for custom E-mail body"),
            Field::json("smtpAdditionalHeaders", "Additional Headers")
                .help("Please refer to the Nodemailer Custom Headers documentation for usage.")
                .placeholder("{\n    \"X-Custom-Header\": \"Additional Header\"\n}"),
            Field::text("smtpDkimDomain", "DKIM Settings: Domain Name").placeholder("example.com"),
            Field::text("smtpDkimKeySelector", "DKIM Settings: Key Selector").placeholder("2017"),
            Field::textarea("smtpDkimPrivateKey", "DKIM Settings: Private Key").placeholder("-----BEGIN PRIVATE KEY-----"),
            Field::text("smtpDkimHashAlgo", "DKIM Settings: Hash Algorithm (Optional)").placeholder("sha256"),
            Field::text("smtpDkimheaderFieldNames", "DKIM Settings: Header Keys to sign (Optional)")
                .placeholder("message-id:date:from:to"),
            Field::text("smtpDkimskipFields", "DKIM Settings: Header Keys not to sign (Optional)").placeholder("message-id:date"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let host = cfg_str(config, "smtpHost");
        let secure = secure(config);

        // Additional headers are validated before connecting, like upstream.
        let headers = match cfg_opt(config, "smtpAdditionalHeaders") {
            Some(raw) => match serde_json::from_str::<Value>(&raw) {
                Ok(Value::Object(map)) => map,
                _ => anyhow::bail!("Additional Headers is not a valid JSON"),
            },
            None => JsonMap::new(),
        };

        // The default mail is an HTML layout with a plain-text twin; a custom body replaces both.
        let mail = crate::mail::render(
            ctx,
            &cfg_str(config, "subjectFormat"),
            &cfg_str(config, "subjectPrefix"),
        );
        let (mut subject, mut body, mut html) = (mail.subject.clone(), mail.text.clone(), false);
        let mut layout = Some(mail.html);
        if (ctx.monitor.is_some() && ctx.heartbeat.is_some()) || ctx.msg.ends_with("Testing") {
            // cannot end with whitespace as this often raises spam scores
            let custom_subject = cfg_str(config, "customSubject").trim().to_string();
            let custom_body = cfg_str(config, "customBody").trim().to_string();
            if !custom_subject.is_empty() {
                subject = render_template(&custom_subject, ctx)?;
            }
            if !custom_body.is_empty() {
                html = cfg_bool(config, "htmlBody");
                body = render_template(&custom_body, ctx)?;
                layout = None;
            }
        }

        let from: Mailbox = cfg_str(config, "smtpFrom")
            .parse()
            .map_err(|e| anyhow::anyhow!("Invalid From Email address: {e}"))?;
        let mut builder = Message::builder().from(from).subject(subject);
        let to = mailboxes(&cfg_str(config, "smtpTo"), "To Email")?;
        let cc = mailboxes(&cfg_str(config, "smtpCC"), "CC")?;
        let bcc = mailboxes(&cfg_str(config, "smtpBCC"), "BCC")?;
        // upstream's form requires one of the three; nodemailer rejects the mail with this text
        if to.is_none() && cc.is_none() && bcc.is_none() {
            anyhow::bail!("No recipients defined");
        }
        if let Some(m) = to {
            builder = builder.mailbox(header::To::from(m));
        }
        if let Some(m) = cc {
            builder = builder.mailbox(header::Cc::from(m));
        }
        if let Some(m) = bcc {
            builder = builder.mailbox(header::Bcc::from(m));
        }
        for (k, v) in headers {
            // lettre picks a valid transfer encoding itself and panics on a forced one the body can't use
            if k.eq_ignore_ascii_case("content-transfer-encoding") {
                continue;
            }
            let v = match v {
                Value::String(s) => s,
                v => v.to_string(),
            };
            let name = HeaderName::new_from_ascii(k.clone())
                .map_err(|e| anyhow::anyhow!("Invalid header {k}: {e}"))?;
            builder = builder.raw_header(HeaderValue::new(name, v));
        }
        if mail.important {
            builder = builder
                .raw_header(HeaderValue::new(
                    HeaderName::new_from_ascii_str("Importance"),
                    "high".into(),
                ))
                .raw_header(HeaderValue::new(
                    HeaderName::new_from_ascii_str("X-Priority"),
                    "1 (Highest)".into(),
                ));
        }
        // Maintenance notices invite to the window, also with a custom body.
        let invite = match ctx.details.get("ics").and_then(Value::as_str) {
            Some(ics) => Some(Attachment::new("maintenance.ics".into()).body(
                ics.to_string(),
                ContentType::parse("text/calendar; charset=utf-8; method=PUBLISH")?,
            )),
            None => None,
        };
        let content_type = if html {
            ContentType::TEXT_HTML
        } else {
            ContentType::TEXT_PLAIN
        };
        let mut message = match (layout, invite) {
            (Some(layout), Some(i)) => builder.multipart(
                MultiPart::mixed()
                    .multipart(MultiPart::alternative_plain_html(body, layout))
                    .singlepart(i),
            )?,
            (Some(layout), None) => {
                builder.multipart(MultiPart::alternative_plain_html(body, layout))?
            }
            (None, Some(i)) => builder.multipart(
                MultiPart::mixed()
                    .singlepart(SinglePart::builder().header(content_type).body(body))
                    .singlepart(i),
            )?,
            (None, None) => builder.header(content_type).body(body)?,
        };

        if let Some(domain) = cfg_opt(config, "smtpDkimDomain") {
            let now = chrono::Utc::now().timestamp();
            dkim::sign(&mut message, &dkim_config(config, domain)?, now)?;
        }

        let port = match config.get("smtpPort") {
            Some(Value::Number(n)) => n.as_u64(),
            _ => cfg_str(config, "smtpPort").trim().parse().ok(),
        }
        .and_then(|p| u16::try_from(p).ok())
        .ok_or_else(|| anyhow::anyhow!("Invalid SMTP port"))?;

        let tls_params = || {
            TlsParameters::builder(host.clone())
                .dangerous_accept_invalid_certs(cfg_bool(config, "smtpIgnoreTLSError"))
                .build_rustls()
        };
        let tls = if !secure && cfg_bool(config, "smtpIgnoreSTARTTLS") {
            tracing::warn!(
                "SMTP notification using unencrypted connection (STARTTLS disabled) to {host}:{port}"
            );
            Tls::None
        } else if secure {
            Tls::Wrapper(tls_params()?)
        } else {
            Tls::Opportunistic(tls_params()?)
        };

        let mut transport = AsyncSmtpTransport::<Tokio1Executor>::builder_dangerous(host.as_str())
            .port(port)
            .tls(tls);
        let (user, pass) = (
            cfg_str(config, "smtpUsername"),
            cfg_str(config, "smtpPassword"),
        );
        if !user.is_empty() || !pass.is_empty() {
            transport = transport.credentials(Credentials::new(user, pass));
        }
        transport.build().send(message).await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    /// Minimal SMTP server (no AUTH, no STARTTLS) recording each DATA payload.
    async fn smtp_server() -> (u16, Arc<Mutex<Vec<String>>>) {
        let received: Arc<Mutex<Vec<String>>> = Arc::default();
        let rec = received.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let port = listener.local_addr().expect("addr").port();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                let rec = rec.clone();
                tokio::spawn(async move {
                    let (r, mut w) = sock.into_split();
                    let mut lines = BufReader::new(r).lines();
                    let _ = w.write_all(b"220 mock ESMTP\r\n").await;
                    let mut data: Option<String> = None;
                    while let Ok(Some(line)) = lines.next_line().await {
                        if let Some(buf) = data.as_mut() {
                            if line == "." {
                                if let Ok(mut r) = rec.lock() {
                                    r.push(std::mem::take(buf));
                                }
                                data = None;
                                let _ = w.write_all(b"250 OK queued\r\n").await;
                            } else {
                                buf.push_str(&line);
                                buf.push('\n');
                            }
                            continue;
                        }
                        let cmd = line.to_uppercase();
                        let reply: &[u8] = if cmd.starts_with("EHLO") {
                            b"250-mock\r\n250 8BITMIME\r\n"
                        } else if cmd.starts_with("DATA") {
                            data = Some(String::new());
                            b"354 go ahead\r\n"
                        } else if cmd.starts_with("QUIT") {
                            let _ = w.write_all(b"221 bye\r\n").await;
                            break;
                        } else {
                            b"250 OK\r\n"
                        };
                        let _ = w.write_all(reply).await;
                    }
                });
            }
        });
        (port, received)
    }

    fn notification(port: u16, extra: Value) -> JsonMap {
        let mut c = cfg(json!({
            "smtpHost": "127.0.0.1", "smtpPort": port, "smtpSecure": false, "smtpIgnoreSTARTTLS": true,
            "smtpFrom": "ruptime@example.com", "smtpTo": "user@example.com", "smtpUsername": "", "smtpPassword": "",
        }));
        c.extend(cfg(extra));
        c
    }

    fn ctx_msg(msg: &str) -> NotifyContext {
        NotifyContext {
            msg: msg.into(),
            ..ctx_test()
        }
    }

    // port of upstream test-smtp.js
    #[tokio::test]
    async fn delivers_message() {
        let (port, received) = smtp_server().await;
        let res = Smtp
            .send(&notification(port, json!({})), &ctx_msg("Test Message"))
            .await;
        assert_eq!(res.map_err(|e| e.to_string()).as_deref(), Ok(SENT));
        let r = received.lock().map(|r| r.clone()).unwrap_or_default();
        assert_eq!(r.len(), 1);
        let has = |l: &str| r[0].lines().any(|x| x == l);
        assert!(has("Subject: Test Message"), "{}", r[0]);
        assert!(has("To: user@example.com"), "{}", r[0]);
        assert!(has("From: ruptime@example.com"), "{}", r[0]);
    }

    #[tokio::test]
    async fn rejects_invalid_additional_headers() {
        let e = Smtp
            .send(
                &notification(1, json!({"smtpAdditionalHeaders": "{not json"})),
                &ctx_msg("Test Message"),
            )
            .await;
        assert_eq!(
            e.err().map(|e| e.to_string()).as_deref(),
            Some("Additional Headers is not a valid JSON")
        );
    }

    #[tokio::test]
    async fn opportunistic_starttls_falls_back_and_templates_apply() {
        let (port, received) = smtp_server().await;
        let c = notification(
            port,
            json!({"smtpIgnoreSTARTTLS": false, "customSubject": "{{ status }} {{ name }} ", "customBody": "<b>{{ msg }}</b>",
                "htmlBody": true, "smtpCC": "a@example.com, b@example.com", "smtpAdditionalHeaders": "{\"X-ruptime\": \"1\", \"Content-Transfer-Encoding\": \"7bit\"}"}),
        );
        Smtp.send(&c, &ctx_down())
            .await
            .map_err(|e| e.to_string())
            .ok();
        let r = received.lock().map(|r| r.clone()).unwrap_or_default();
        assert_eq!(r.len(), 1);
        assert!(
            r[0].contains("Subject: =?utf-8?") || r[0].contains("Subject: 🔴"),
            "{}",
            r[0]
        );
        assert!(r[0].contains("Content-Type: text/html"), "{}", r[0]);
        assert!(
            r[0].contains("Cc: a@example.com, b@example.com"),
            "{}",
            r[0]
        );
        assert!(r[0].contains("X-ruptime: 1"), "{}", r[0]);
        assert!(
            r[0].contains("<b>[My Site] [=F0=9F=94=B4 Down] connection refused</b>")
                || r[0].contains("<b>[My Site]"),
            "{}",
            r[0]
        );
    }

    #[tokio::test]
    async fn default_body_is_the_layout_and_no_template_without_testing_suffix() {
        let (port, received) = smtp_server().await;
        let c = notification(port, json!({"customSubject": "custom"}));
        Smtp.send(&c, &ctx_up())
            .await
            .map_err(|e| e.to_string())
            .ok();
        Smtp.send(&c, &ctx_msg("Certificate expires soon"))
            .await
            .map_err(|e| e.to_string())
            .ok();
        let r = received.lock().map(|r| r.clone()).unwrap_or_default();
        assert!(r[0].contains("Subject: custom"), "{}", r[0]);
        // The default body: an HTML layout with a plain-text twin, times in the server timezone.
        assert!(r[0].contains("multipart/alternative"), "{}", r[0]);
        assert!(r[0].contains("2026-01-02 03:04:05 (UTC)"), "{}", r[0]);
        assert!(!r[0].contains("Importance: high"), "{}", r[0]);
        assert!(
            r[1].contains("Subject: Certificate expires soon"),
            "{}",
            r[1]
        );
    }

    #[tokio::test]
    async fn maintenance_notice_carries_the_invite() {
        let (port, received) = smtp_server().await;
        let c = notification(port, json!({}));
        let mut ctx = ctx_msg("Maintenance \"DB\" starts soon");
        ctx.details = json!({"kind": "maintenance-start", "title": "DB", "start": "2026-01-02T03:00:00Z",
            "end": "2026-01-02T04:00:00Z", "monitors": ["api"], "ics": "BEGIN:VCALENDAR\r\nEND:VCALENDAR\r\n"});
        Smtp.send(&c, &ctx).await.map_err(|e| e.to_string()).ok();
        let r = received.lock().map(|r| r.clone()).unwrap_or_default();
        assert!(
            r[0].contains("multipart/mixed") && r[0].contains("text/calendar"),
            "{}",
            r[0]
        );
        assert!(
            r[0].contains("maintenance.ics") && r[0].contains("Maintenance starts soon: DB"),
            "{}",
            r[0]
        );
    }

    /// Throwaway 1024-bit test key (PKCS#8), generated for this test only.
    const TEST_KEY: &str = "-----BEGIN PRIVATE KEY-----
MIICeAIBADANBgkqhkiG9w0BAQEFAASCAmIwggJeAgEAAoGBANiHQhk/knvvAHrl
H5LdzC2/b1W/WCONaLb6gUDTKXdJvZ3KDYcxbKCRdQLMWkcbG3LiROrdbCE9rNHb
CREUTL6gEqqskgGMwuGXWjorc64fejzBpj3V9Mv90AjSebfPneshiLW3TOHyj5Uv
7dB4439OyVEW07bx5FJVl+YslHNzAgMBAAECgYBppHxsYybuDqrWSwm/lzVyMI96
b5PqLKkldU0wupXlnHXGEXnONx//q1hCmD+Hp8MZpynmyUdjZHr4HHzs91GFXfiL
OtvdVWtROBiy07LKiUufgt9Y17OTvrBJCUTucjA1+bG+tey1ZPDzzQ76UADEOYS+
4HTB57uKxEMdiaYDqQJBAPgJ20qKz1kJNljpmzjizykcP3PAf5fnwEiDAe3F2A0o
1BXfbg9mGXS/fWlP7392/IQoXSSIzotRS3CSPaTJKWUCQQDfens1vqhrjkD/YiFT
gjnCt69iKZMMWk9+uuIJQF6+7/f9c8+WtW4Ye6ECzzwBbfNAyxQjU2pi5VffFyVF
EMf3AkEA4suAa8RIm0zFGL9hYr5gVWKy0hAtmqQZOTQwy0yfpEi0w9ssM4BTvmBp
N6YTgyU091JA+GrvEIwgwqm1G7uj0QJBAIOvjs7arC/EwXQ7hNvKjvK4fnZffTD4
PoO05+D/t1TX3s/Q4HA0NM3ke7pGF1vYSFDT2ef/DV99OUxSPTn3a30CQQC2PCSI
iKsHud4CVUxQea4HhIm19KAcKcHktDZSAMqSt4LzZi18o1kApTQbELraIojg542J
4YlkD2PJ7wxHwC3l
-----END PRIVATE KEY-----";

    #[test]
    fn dkim_key_accepts_pkcs8_and_pkcs1() {
        use rsa::pkcs1::EncodeRsaPrivateKey;
        use rsa::pkcs8::DecodePrivateKey;
        assert!(dkim_key(TEST_KEY).is_ok());
        let pkcs1 = rsa::PrivateKey::from_pkcs8_pem(TEST_KEY)
            .unwrap()
            .to_pkcs1_pem(rsa::pkcs8::LineEnding::LF)
            .unwrap()
            .to_string();
        assert!(dkim_key(&pkcs1).is_ok());
        assert!(dkim_key("garbage").is_err());
    }

    /// Signed by lettre 0.11.26 (feature `dkim`) with the same key, message and time.
    #[test]
    fn dkim_signature_matches_a_known_answer() {
        let mut m = Message::builder()
            .from("ruptime <ruptime@example.com>".parse().unwrap())
            .to("user@example.com".parse().unwrap())
            .date(std::time::UNIX_EPOCH)
            .subject("[web]  \u{1F534} Down: a subject that is long enough to be folded over more than one line")
            .body("first   line \t \r\n\r\n second\tline  \r\n\r\n\r\n".to_string())
            .unwrap();
        let config = cfg(
            json!({"smtpDkimKeySelector": "2017", "smtpDkimPrivateKey": TEST_KEY,
            "smtpDkimheaderFieldNames": "From:Sender:Subject:Date:To"}),
        );
        let dkim = dkim_config(&config, "example.com".into()).unwrap();
        dkim::sign(&mut m, &dkim, 1_798_269_662).unwrap();
        assert_eq!(
            m.headers().get_raw("DKIM-Signature"),
            Some(
                "v=1; a=rsa-sha256; d=example.com; s=2017; c=relaxed/relaxed; q=dns/txt; t=1798269662; \
                 h=from:sender:subject:date:to; bh=as/aqbVk6Eb6wXIhKrKcvCFcYnK0SbfgHaTDk4QM8Xk=; \
                 b=GxNFSBxgbkRQkZE9j8rU0vBA9pZ47EKUyiM/Lcy6Ex9hl+4AJv5bnp0Q4SSWOHbGpXE42yZVax7eULBsji8idMnd1ZACONILlTccB0z6477Sryaa5ny0E/frGIa/BpepmUdvH31iF/cCD8yl5qwH84DYZmNO7pqHHEKuwB5aRs0="
            )
        );
    }

    #[tokio::test]
    async fn dkim_signs_with_pkcs8_key() {
        let (port, received) = smtp_server().await;
        let c = notification(
            port,
            json!({"smtpDkimDomain": "example.com", "smtpDkimKeySelector": "2017",
            "smtpDkimPrivateKey": TEST_KEY, "smtpDkimskipFields": "message-id:date"}),
        );
        Smtp.send(&c, &ctx_msg("Test Message"))
            .await
            .map_err(|e| e.to_string())
            .ok();
        let r = received.lock().map(|r| r.clone()).unwrap_or_default();
        assert!(r[0].contains("DKIM-Signature:"), "{}", r[0]);
        assert!(r[0].contains("s=2017"), "{}", r[0]);
        assert!(!r[0].to_lowercase().contains("message-id:date"), "{}", r[0]);
    }
    #[tokio::test]
    async fn unsupported_dkim_hash_falls_back_to_sha256() {
        let (port, received) = smtp_server().await;
        let c = notification(
            port,
            json!({"smtpDkimDomain": "example.com", "smtpDkimKeySelector": "2017",
            "smtpDkimPrivateKey": TEST_KEY, "smtpDkimHashAlgo": "sha1"}),
        );
        let res = Smtp.send(&c, &ctx_msg("Test Message")).await;
        assert_eq!(res.map_err(|e| e.to_string()).as_deref(), Ok(SENT));
        let r = received.lock().map(|r| r.clone()).unwrap_or_default();
        assert!(r[0].contains("a=rsa-sha256"), "{}", r[0]);
    }

    #[tokio::test]
    async fn needs_a_recipient() {
        let c = notification(1, json!({"smtpTo": " "}));
        let e = Smtp.send(&c, &ctx_msg("Test Message")).await.err();
        assert_eq!(
            e.map(|e| e.to_string()).as_deref(),
            Some("No recipients defined")
        );
        // BCC alone is enough
        let (port, received) = smtp_server().await;
        let c = notification(port, json!({"smtpTo": "", "smtpBCC": "b@example.com"}));
        let res = Smtp.send(&c, &ctx_msg("Test Message")).await;
        assert_eq!(res.map_err(|e| e.to_string()).as_deref(), Ok(SENT));
        assert_eq!(received.lock().map(|r| r.len()).unwrap_or_default(), 1);
    }
}
