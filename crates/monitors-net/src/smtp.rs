//! Monitor type `smtp`. Upstream: `server/monitor-types/smtp.js` (nodemailer `verify()`).
//! Same handshake without sending mail: greeting, EHLO, STARTTLS per `smtpSecurity`, QUIT.
use std::sync::Arc;

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType, TlsInfo};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;

use crate::common::{self, cfg_str};

pub struct Smtp;

#[derive(Clone, Copy, PartialEq)]
enum Security {
    /// SMTPS: TLS from the first byte.
    Secure,
    /// Never upgrade.
    NoStartTls,
    /// Upgrade or fail.
    StartTls,
    /// nodemailer default: upgrade when the server offers STARTTLS.
    Opportunistic,
}

/// Longest reply read, in bytes; without a limit a server that never ends its reply fills the memory.
const MAX_REPLY: u64 = 64 * 1024;

/// Read one (possibly multi-line) reply: (code, full text).
async fn reply<S: AsyncRead + Unpin>(s: &mut BufReader<S>) -> anyhow::Result<(u16, String)> {
    let mut s = s.take(MAX_REPLY);
    let mut text = String::new();
    loop {
        let mut line = String::new();
        // at the limit `take` reports the end of the stream, which would pass off a cut line as a whole one
        if s.read_line(&mut line).await? == 0 || (s.limit() == 0 && !line.ends_with('\n')) {
            anyhow::bail!("Connection closed unexpectedly or reply too long");
        }
        text.push_str(&line);
        // "250-..." continues, "250 ..." ends the reply
        if line.len() < 4 || line.as_bytes()[3] != b'-' {
            let code = line
                .get(..3)
                .and_then(|c| c.parse().ok())
                .ok_or_else(|| anyhow::anyhow!("Invalid SMTP reply: {}", line.trim()))?;
            return Ok((code, text));
        }
    }
}

async fn command<S: AsyncRead + AsyncWrite + Unpin>(
    s: &mut BufReader<S>,
    cmd: &str,
) -> anyhow::Result<(u16, String)> {
    s.get_mut()
        .write_all(format!("{cmd}\r\n").as_bytes())
        .await?;
    reply(s).await
}

fn expect(code: u16, want: u16, text: &str, what: &str) -> anyhow::Result<()> {
    if code != want {
        anyhow::bail!("{what} failed: {}", text.trim());
    }
    Ok(())
}

/// EHLO (HELO fallback); returns the EHLO text for capability checks.
async fn hello<S: AsyncRead + AsyncWrite + Unpin>(s: &mut BufReader<S>) -> anyhow::Result<String> {
    let (code, text) = command(s, "EHLO [127.0.0.1]").await?;
    if code == 250 {
        return Ok(text);
    }
    let (code, text) = command(s, "HELO [127.0.0.1]").await?;
    expect(code, 250, &text, "HELO")?;
    Ok(String::new())
}

async fn quit<S: AsyncRead + AsyncWrite + Unpin>(s: &mut BufReader<S>) {
    let _ = command(s, "QUIT").await;
}

async fn tls(
    tcp: TcpStream,
    host: &str,
) -> anyhow::Result<tokio_rustls::client::TlsStream<TcpStream>> {
    let connector = tokio_rustls::TlsConnector::from(Arc::new(common::tls_client_config()?));
    let name = rustls::pki_types::ServerName::try_from(host.to_string())?;
    Ok(connector.connect(name, tcp).await?)
}

/// The verified chain of a TLS session, for certificate expiry (leaf first).
fn chain(s: &BufReader<tokio_rustls::client::TlsStream<TcpStream>>) -> Option<TlsInfo> {
    let certs = s.get_ref().get_ref().1.peer_certificates()?;
    common::tls_info_from_chain(certs, true, chrono::Utc::now())
}

/// Verifies the server; returns its certificate when the session used TLS.
async fn verify(host: &str, port: u16, security: Security) -> anyhow::Result<Option<TlsInfo>> {
    let tcp = TcpStream::connect((host, port)).await?;
    if security == Security::Secure {
        let mut s = BufReader::new(tls(tcp, host).await?);
        let (code, text) = reply(&mut s).await?;
        expect(code, 220, &text, "Greeting")?;
        hello(&mut s).await?;
        quit(&mut s).await;
        return Ok(chain(&s));
    }
    let mut s = BufReader::new(tcp);
    let (code, text) = reply(&mut s).await?;
    expect(code, 220, &text, "Greeting")?;
    let caps = hello(&mut s).await?;
    let offers_starttls = caps.lines().any(|l| {
        l.get(4..)
            .is_some_and(|c| c.trim().eq_ignore_ascii_case("STARTTLS"))
    });
    let upgrade = match security {
        Security::StartTls if !offers_starttls => anyhow::bail!("Server does not support STARTTLS"),
        Security::StartTls => true,
        Security::Opportunistic => offers_starttls,
        _ => false,
    };
    if !upgrade {
        quit(&mut s).await;
        return Ok(None);
    }
    let (code, text) = command(&mut s, "STARTTLS").await?;
    expect(code, 220, &text, "STARTTLS")?;
    let mut s = BufReader::new(tls(s.into_inner(), host).await?);
    hello(&mut s).await?;
    quit(&mut s).await;
    Ok(chain(&s))
}

#[async_trait]
impl MonitorType for Smtp {
    fn id(&self) -> &'static str {
        "smtp"
    }
    fn name(&self) -> &'static str {
        "SMTP"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::select(
            "smtpSecurity",
            "SMTP Security",
            &[("secure", "SMTPS"), ("nostarttls", "Ignore STARTTLS"), ("starttls", "Use STARTTLS")],
        )
        .help("'SMTPS' tests that SMTP/TLS is working; 'Ignore TLS' connects over plaintext; 'STARTTLS' connects, issues a STARTTLS command and verifies the server certificate. None of these send an email.")]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let m = &ctx.monitor;
        let host = common::hostname(m)?;
        let port = m
            .port
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p != 0)
            .unwrap_or(25);
        let security = match cfg_str(&m.config, "smtpSecurity") {
            Some("secure") => Security::Secure,
            Some("nostarttls") => Security::NoStartTls,
            Some("starttls") => Security::StartTls,
            _ => Security::Opportunistic,
        };
        let res = match tokio::time::timeout(common::timeout(m), verify(host, port, security)).await
        {
            Ok(r) => r,
            Err(_) => Err(anyhow::anyhow!("Connection timeout")),
        };
        let tls = res.map_err(|e| anyhow::anyhow!("SMTP connection doesn't verify: Error: {e}"))?;
        let mut r = CheckResult::up("SMTP connection verifies successfully", None);
        r.tls = tls;
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::ctx;

    async fn fake_smtp(starttls: bool) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            sock.write_all(b"220 test ESMTP\r\n").await.unwrap();
            let mut buf = [0u8; 512];
            loop {
                let n = sock.read(&mut buf).await.unwrap_or(0);
                if n == 0 {
                    break;
                }
                let cmd = String::from_utf8_lossy(&buf[..n]).to_string();
                let answer: &[u8] = if cmd.starts_with("EHLO") {
                    if starttls {
                        b"250-test\r\n250-STARTTLS\r\n250 SIZE 1000\r\n"
                    } else {
                        b"250-test\r\n250 SIZE 1000\r\n"
                    }
                } else if cmd.starts_with("QUIT") {
                    b"221 bye\r\n"
                } else {
                    b"502 nope\r\n"
                };
                sock.write_all(answer).await.unwrap();
            }
        });
        port
    }

    fn smtp_ctx(port: u16, security: &str) -> CheckContext {
        let mut c = ctx("smtp", "", serde_json::json!({"smtpSecurity": security}));
        c.monitor.hostname = Some("127.0.0.1".into());
        c.monitor.port = Some(i32::from(port));
        c
    }

    #[tokio::test]
    async fn plaintext_verifies() {
        let port = fake_smtp(false).await;
        let r = Smtp.check(&smtp_ctx(port, "nostarttls")).await.unwrap();
        assert_eq!(r.msg, "SMTP connection verifies successfully");
        let port = fake_smtp(false).await;
        assert!(Smtp.check(&smtp_ctx(port, "")).await.is_ok());
    }

    #[tokio::test]
    async fn endless_reply_is_an_error() {
        for start in ["", "250 "] {
            let mut s = BufReader::new(start.as_bytes().chain(tokio::io::repeat(b'-')));
            assert!(reply(&mut s).await.is_err(), "{start:?}");
        }
    }

    #[tokio::test]
    async fn starttls_required_but_missing() {
        let port = fake_smtp(false).await;
        let err = Smtp.check(&smtp_ctx(port, "starttls")).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "SMTP connection doesn't verify: Error: Server does not support STARTTLS"
        );
    }

    #[tokio::test]
    async fn starttls_rejected() {
        let port = fake_smtp(true).await;
        let err = Smtp.check(&smtp_ctx(port, "starttls")).await.unwrap_err();
        assert_eq!(
            err.to_string(),
            "SMTP connection doesn't verify: Error: STARTTLS failed: 502 nope"
        );
    }
}
