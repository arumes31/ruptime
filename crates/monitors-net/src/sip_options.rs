//! Monitor type `sip-options`. Upstream: `server/monitor-types/sip-options.js`, which shells out
//! to `sipsak`. This port sends the SIP OPTIONS request itself over UDP (no external binary),
//! waits up to 3 s like upstream, and reports the "200 OK" status line as the message.
use std::time::{Duration, Instant};

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use tokio::net::UdpSocket;

use crate::common;

pub struct SipOptions;

const SIP_TIMEOUT: Duration = Duration::from_secs(3);

fn token() -> String {
    format!("{:016x}", rand::random::<u64>())
}

/// IPv6 literals are bracketed in SIP URIs and Via (RFC 3261 §25.1); names and IPv4 stay as is.
fn sip_host(host: &str) -> String {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    match bare.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V6(a)) => format!("[{a}]"),
        _ => bare.to_string(),
    }
}

pub fn options_request(host: &str, port: u16, local: std::net::SocketAddr) -> String {
    let (branch, tag, call_id) = (token(), token(), token());
    let (host, ip) = (sip_host(host), sip_host(&local.ip().to_string()));
    let lport = local.port();
    format!(
        "OPTIONS sip:{host}:{port} SIP/2.0\r\n\
         Via: SIP/2.0/UDP {ip}:{lport};branch=z9hG4bK{branch};rport\r\n\
         Max-Forwards: 70\r\n\
         From: <sip:sipsak@{host}>;tag={tag}\r\n\
         To: <sip:{host}:{port}>\r\n\
         Call-ID: {call_id}@{ip}\r\n\
         CSeq: 1 OPTIONS\r\n\
         Contact: <sip:sipsak@{ip}:{lport}>\r\n\
         Accept: application/sdp\r\n\
         User-Agent: {}\r\n\
         Content-Length: 0\r\n\r\n",
        common::USER_AGENT
    )
}

/// The upstream parser: the first line containing "200 OK" is the UP message.
pub fn parse_response(res: &str) -> Option<&str> {
    res.split('\n')
        .map(|l| l.trim_end_matches('\r'))
        .find(|l| l.contains("200 OK"))
}

async fn query(host: &str, port: u16) -> anyhow::Result<String> {
    let bare = host.trim_start_matches('[').trim_end_matches(']');
    let addr = tokio::net::lookup_host((bare, port))
        .await?
        .next()
        .ok_or_else(|| anyhow::anyhow!("Could not resolve {host}"))?;
    let sock = UdpSocket::bind(if addr.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    })
    .await?;
    sock.connect(addr).await?;
    let req = options_request(host, port, sock.local_addr()?);
    sock.send(req.as_bytes()).await?;
    let deadline = Instant::now() + SIP_TIMEOUT;
    let mut buf = vec![0u8; 65535];
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let n = tokio::time::timeout(left, sock.recv(&mut buf))
            .await
            .map_err(|_| {
                anyhow::anyhow!("No response to SIP OPTIONS request from {host}:{port}")
            })??;
        let text = String::from_utf8_lossy(&buf[..n]).into_owned();
        // skip provisional 1xx responses
        if !text.starts_with("SIP/2.0 1") {
            return Ok(text);
        }
    }
}

#[async_trait]
impl MonitorType for SipOptions {
    fn id(&self) -> &'static str {
        "sip-options"
    }
    fn name(&self) -> &'static str {
        "SIP Options Ping"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let host = common::hostname(&ctx.monitor)?;
        let port = ctx
            .monitor
            .port
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p != 0)
            .unwrap_or(5060);
        let start = Instant::now();
        let res = query(host, port).await?;
        match parse_response(&res) {
            Some(line) => Ok(CheckResult::up(line, Some(common::elapsed_ms(start)))),
            None => anyhow::bail!("{}", res.lines().next().unwrap_or("Empty SIP response")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::ctx;

    // Ported from upstream test/backend-test/monitors/test-sip-options.js
    #[test]
    fn parsing() {
        assert_eq!(parse_response("SIP/2.0 200 OK\n"), Some("SIP/2.0 200 OK"));
        assert_eq!(parse_response("SIP/2.0 404 Not Found\n"), None);
    }

    #[test]
    fn ipv6_is_bracketed() {
        let req = options_request("2001:db8::1", 5060, "[2001:db8::2]:40000".parse().unwrap());
        assert!(req.starts_with("OPTIONS sip:[2001:db8::1]:5060 SIP/2.0\r\n"));
        assert!(req.contains("Via: SIP/2.0/UDP [2001:db8::2]:40000;"));
        assert!(req.contains("Contact: <sip:sipsak@[2001:db8::2]:40000>"));
        let v4 = options_request("example.com", 5060, "10.0.0.1:5000".parse().unwrap());
        assert!(
            v4.contains("Via: SIP/2.0/UDP 10.0.0.1:5000;")
                && v4.contains("To: <sip:example.com:5060>")
        );
    }

    async fn server(reply: &'static str) -> u16 {
        let sock = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = sock.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            if let Ok((n, peer)) = sock.recv_from(&mut buf).await {
                assert!(String::from_utf8_lossy(&buf[..n]).starts_with("OPTIONS sip:127.0.0.1:"));
                let _ = sock.send_to(b"SIP/2.0 100 Trying\r\n\r\n", peer).await;
                let _ = sock.send_to(reply.as_bytes(), peer).await;
            }
        });
        port
    }

    #[tokio::test]
    async fn local_server() {
        let mut c = ctx("sip-options", "", serde_json::json!({}));
        c.monitor.hostname = Some("127.0.0.1".into());
        c.monitor.port = Some(i32::from(
            server("SIP/2.0 200 OK\r\nCSeq: 1 OPTIONS\r\n\r\n").await,
        ));
        assert_eq!(SipOptions.check(&c).await.unwrap().msg, "SIP/2.0 200 OK");
        c.monitor.port = Some(i32::from(server("SIP/2.0 404 Not Found\r\n\r\n").await));
        assert_eq!(
            SipOptions.check(&c).await.unwrap_err().to_string(),
            "SIP/2.0 404 Not Found"
        );
    }
}
