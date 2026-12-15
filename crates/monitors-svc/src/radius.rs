//! Monitor type `radius`. Upstream: server/model/monitor.js (radius branch), server/util.ts `radius()`,
//! server/radius-client.js. Hand-written RFC 2865 Access-Request with PAP User-Password.
use std::time::{Duration, Instant};

use hmac::{Hmac, KeyInit, Mac};
use md5::{Digest, Md5};
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use tokio::net::UdpSocket;

use crate::util::{cfg_str, elapsed_ms};

pub struct Radius;

const USER_NAME: u8 = 1;
const USER_PASSWORD: u8 = 2;
const CALLED_STATION_ID: u8 = 30;
const CALLING_STATION_ID: u8 = 31;
const MESSAGE_AUTHENTICATOR: u8 = 80;

pub(crate) struct Request<'a> {
    pub username: &'a str,
    pub password: &'a str,
    pub called_station_id: &'a str,
    pub calling_station_id: &'a str,
    pub secret: &'a str,
}

/// RFC 2865 §5.2 User-Password hiding.
fn hide_password(password: &[u8], secret: &[u8], authenticator: &[u8; 16]) -> Vec<u8> {
    let mut padded = password.to_vec();
    padded.resize(password.len().div_ceil(16).max(1) * 16, 0);
    let mut out = Vec::with_capacity(padded.len());
    let mut prev: Vec<u8> = authenticator.to_vec();
    for chunk in padded.chunks(16) {
        let b = Md5::new()
            .chain_update(secret)
            .chain_update(&prev)
            .finalize();
        let c: Vec<u8> = chunk.iter().zip(b.iter()).map(|(p, k)| p ^ k).collect();
        out.extend_from_slice(&c);
        prev = c;
    }
    out
}

fn encode(id: u8, authenticator: &[u8; 16], req: &Request<'_>) -> anyhow::Result<Vec<u8>> {
    // Message-Authenticator (RFC 3579) first, as servers patched for BlastRADIUS (FreeRADIUS 3.2.5+)
    // drop requests without it; filled in below once the whole packet is known.
    let mut attrs = vec![MESSAGE_AUTHENTICATOR, 18];
    attrs.extend_from_slice(&[0u8; 16]);
    let password = hide_password(
        req.password.as_bytes(),
        req.secret.as_bytes(),
        authenticator,
    );
    for (t, v) in [
        (USER_NAME, req.username.as_bytes()),
        (USER_PASSWORD, password.as_slice()),
        (CALLING_STATION_ID, req.calling_station_id.as_bytes()),
        (CALLED_STATION_ID, req.called_station_id.as_bytes()),
    ] {
        // Text attributes must not be empty (RFC 2865 §5); skip unset station ids.
        if v.is_empty() {
            continue;
        }
        let len = u8::try_from(v.len() + 2).map_err(|_| {
            anyhow::anyhow!("RADIUS packet encoding failed: attribute {t} is too long")
        })?;
        attrs.push(t);
        attrs.push(len);
        attrs.extend_from_slice(v);
    }
    let total = u16::try_from(20 + attrs.len())
        .map_err(|_| anyhow::anyhow!("RADIUS packet encoding failed: too long"))?;
    let mut pkt = vec![1, id];
    pkt.extend_from_slice(&total.to_be_bytes());
    pkt.extend_from_slice(authenticator);
    pkt.extend_from_slice(&attrs);
    let mut mac = Hmac::<Md5>::new_from_slice(req.secret.as_bytes())
        .map_err(|e| anyhow::anyhow!("RADIUS packet encoding failed: {e}"))?;
    mac.update(&pkt);
    pkt[22..38].copy_from_slice(&mac.finalize().into_bytes());
    Ok(pkt)
}

fn code_name(code: u8) -> String {
    match code {
        1 => "Access-Request".into(),
        2 => "Access-Accept".into(),
        3 => "Access-Reject".into(),
        4 => "Accounting-Request".into(),
        5 => "Accounting-Response".into(),
        11 => "Access-Challenge".into(),
        12 => "Status-Server".into(),
        13 => "Status-Client".into(),
        other => other.to_string(),
    }
}

/// Send the Access-Request (one retry) and return the response code name (upstream `radius()`).
pub(crate) async fn access_request(
    host: &str,
    port: u16,
    req: &Request<'_>,
    timeout: Duration,
) -> anyhow::Result<String> {
    let fail = |e: String| anyhow::anyhow!("RADIUS authentication failed for {host}:{port}: {e}");
    let id: u8 = rand_byte();
    let mut authenticator = [0u8; 16];
    authenticator.iter_mut().for_each(|b| *b = rand_byte());
    let pkt = encode(id, &authenticator, req).map_err(|e| fail(e.to_string()))?;

    let addr = tokio::net::lookup_host((host, port))
        .await
        .ok()
        .and_then(|mut a| a.next())
        .ok_or_else(|| {
            fail(format!(
                "Failed to send RADIUS request: cannot resolve {host}"
            ))
        })?;
    let local = if addr.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    };
    let sock = UdpSocket::bind(local)
        .await
        .map_err(|e| fail(format!("RADIUS socket error: {e}")))?;
    sock.connect(addr)
        .await
        .map_err(|e| fail(format!("Failed to send RADIUS request: {e}")))?;
    let mut buf = [0u8; 4096];
    let mut attempts = 0;
    let code = loop {
        attempts += 1;
        sock.send(&pkt)
            .await
            .map_err(|e| fail(format!("Failed to send RADIUS request: {e}")))?;
        match tokio::time::timeout(timeout, sock.recv(&mut buf)).await {
            Ok(Ok(n)) if n >= 20 && buf[1] == id => {
                verify_response(&buf[..n], &authenticator, req.secret.as_bytes())
                    .map_err(|e| fail(e.to_string()))?;
                break buf[0];
            }
            Ok(Ok(_)) => {
                return Err(fail(
                    "RADIUS response decoding failed: invalid packet".into(),
                ));
            }
            Ok(Err(e)) => return Err(fail(format!("RADIUS socket error: {e}"))),
            Err(_) if attempts < 2 => continue,
            Err(_) => {
                return Err(fail(format!(
                    "RADIUS request timeout after {attempts} attempts"
                )));
            }
        }
    };
    let name = code_name(code);
    if code == 3 {
        anyhow::bail!("RADIUS {name} from {host}:{port}");
    }
    Ok(name)
}

/// RFC 2865 §3 Response Authenticator check, so a spoofed reply cannot report UP.
/// (Upstream does not verify; this is a deliberate hardening.)
fn verify_response(pkt: &[u8], request_auth: &[u8; 16], secret: &[u8]) -> anyhow::Result<()> {
    let len = usize::from(u16::from_be_bytes([pkt[2], pkt[3]]));
    if len < 20 || len > pkt.len() {
        anyhow::bail!("RADIUS response decoding failed: invalid length");
    }
    let expected = Md5::new()
        .chain_update(&pkt[..4])
        .chain_update(request_auth)
        .chain_update(&pkt[20..len])
        .chain_update(secret)
        .finalize();
    if expected.as_slice() != &pkt[4..20] {
        anyhow::bail!(
            "RADIUS response decoding failed: invalid response authenticator (wrong secret?)"
        );
    }
    Ok(())
}

fn rand_byte() -> u8 {
    rand::random()
}

#[async_trait]
impl MonitorType for Radius {
    fn id(&self) -> &'static str {
        "radius"
    }
    fn name(&self) -> &'static str {
        "Radius"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("radiusUsername", "Radius Username").required(),
            Field::password("radiusPassword", "Radius Password").required(),
            Field::password("radiusSecret", "Radius Secret")
                .required()
                .help("Shared Secret between client and server"),
            Field::text("radiusCalledStationId", "Called Station Id")
                .required()
                .help("Identifier of the called device"),
            Field::text("radiusCallingStationId", "Calling Station Id")
                .required()
                .help("Identifier of the calling device"),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let m = &ctx.monitor;
        let host = m.hostname.clone().unwrap_or_default();
        let port = m
            .port
            .map_or(Ok(1812), u16::try_from)
            .map_err(|_| anyhow::anyhow!("Invalid port"))?;
        let (username, password, secret) = (
            cfg_str(m, "radiusUsername"),
            cfg_str(m, "radiusPassword"),
            cfg_str(m, "radiusSecret"),
        );
        let (called, calling) = (
            cfg_str(m, "radiusCalledStationId"),
            cfg_str(m, "radiusCallingStationId"),
        );
        let req = Request {
            username: &username,
            password: &password,
            called_station_id: &called,
            calling_station_id: &calling,
            secret: &secret,
        };
        let start = Instant::now();
        let timeout = Duration::from_secs_f64((f64::from(m.interval.max(1)) * 0.4).max(0.1));
        let code = access_request(&host, port, &req, timeout).await?;
        Ok(CheckResult::up(code, Some(elapsed_ms(start))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECRET: &str = "testing123";

    #[test]
    fn password_hiding_roundtrip() {
        let auth = [7u8; 16];
        let hidden = hide_password(b"testpw", SECRET.as_bytes(), &auth);
        assert_eq!(hidden.len(), 16);
        let b = Md5::new()
            .chain_update(SECRET)
            .chain_update(auth)
            .finalize();
        let plain: Vec<u8> = hidden.iter().zip(b.iter()).map(|(c, k)| c ^ k).collect();
        assert_eq!(&plain[..6], b"testpw");
        assert!(plain[6..].iter().all(|&x| x == 0));
    }

    /// Known answer from RFC 2865 §7.1 (user nemo, password "arctangent", secret "xyzzy5461").
    #[test]
    fn rfc2865_example_packet() {
        let auth: [u8; 16] = [
            0x0f, 0x40, 0x3f, 0x94, 0x73, 0x97, 0x80, 0x57, 0xbd, 0x83, 0xd5, 0xcb, 0x98, 0xf4,
            0x22, 0x7a,
        ];
        let req = Request {
            username: "nemo",
            password: "arctangent",
            called_station_id: "",
            calling_station_id: "",
            secret: "xyzzy5461",
        };
        let pkt = encode(0, &auth, &req).unwrap();
        let expected_attrs: [u8; 24] = [
            0x01, 0x06, 0x6e, 0x65, 0x6d, 0x6f, 0x02, 0x12, 0x0d, 0xbe, 0x70, 0x8d, 0x93, 0xd4,
            0x13, 0xce, 0x31, 0x96, 0xe4, 0x3f, 0x78, 0x2a, 0x0a, 0xee,
        ];
        // RFC attributes after an 18-byte Message-Authenticator (RFC 3579)
        assert_eq!(&pkt[..4], &[0x01, 0x00, 0x00, 0x3e]);
        assert_eq!(&pkt[4..20], &auth);
        assert_eq!(&pkt[20..22], &[MESSAGE_AUTHENTICATOR, 18]);
        assert_eq!(&pkt[38..], &expected_attrs);
        // HMAC-MD5 over the packet with the authenticator zeroed
        let mut zeroed = pkt.clone();
        zeroed[22..38].fill(0);
        let mut mac = Hmac::<Md5>::new_from_slice(b"xyzzy5461").unwrap();
        mac.update(&zeroed);
        assert_eq!(&pkt[22..38], mac.finalize().into_bytes().as_slice());

        // The RFC's Access-Accept reply to that request verifies; a wrong secret does not.
        let accept: [u8; 38] = [
            0x02, 0x00, 0x00, 0x26, 0x86, 0xfe, 0x22, 0x0e, 0x76, 0x24, 0xba, 0x2a, 0x10, 0x05,
            0xf6, 0xbf, 0x9b, 0x55, 0xe0, 0xb2, 0x06, 0x06, 0x00, 0x00, 0x00, 0x01, 0x0f, 0x06,
            0x00, 0x00, 0x00, 0x00, 0x0e, 0x06, 0xc0, 0xa8, 0x01, 0x03,
        ];
        assert!(verify_response(&accept, &auth, b"xyzzy5461").is_ok());
        assert!(
            verify_response(&accept, &auth, b"wrong")
                .unwrap_err()
                .to_string()
                .contains("invalid response authenticator")
        );
    }

    /// UDP server answering every request with `code`, using a proper response authenticator.
    async fn server(code: u8) -> u16 {
        server_at("127.0.0.1:0", code).await
    }

    async fn server_at(bind: &str, code: u8) -> u16 {
        let sock = UdpSocket::bind(bind).await.unwrap();
        let port = sock.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut buf = [0u8; 4096];
            while let Ok((n, peer)) = sock.recv_from(&mut buf).await {
                let req = &buf[..n];
                let mut resp = vec![code, req[1], 0, 20];
                let auth = Md5::new()
                    .chain_update(&resp)
                    .chain_update(&req[4..20])
                    .chain_update(SECRET)
                    .finalize();
                resp.extend_from_slice(&auth);
                let _ = sock.send_to(&resp, peer).await;
            }
        });
        port
    }

    fn req() -> Request<'static> {
        Request {
            username: "bob",
            password: "testpw",
            called_station_id: "called",
            calling_station_id: "calling",
            secret: SECRET,
        }
    }

    #[tokio::test]
    async fn challenge_accept_reject() {
        let t = Duration::from_secs(2);
        let p = server(11).await;
        assert_eq!(
            access_request("127.0.0.1", p, &req(), t).await.unwrap(),
            "Access-Challenge"
        );
        let p = server(2).await;
        assert_eq!(
            access_request("127.0.0.1", p, &req(), t).await.unwrap(),
            "Access-Accept"
        );
        let p = server_at("[::1]:0", 2).await;
        assert_eq!(
            access_request("::1", p, &req(), t).await.unwrap(),
            "Access-Accept"
        );
        let p = server(3).await;
        let e = access_request("127.0.0.1", p, &req(), t)
            .await
            .unwrap_err()
            .to_string();
        assert!(e.starts_with("RADIUS Access-Reject from 127.0.0.1:"), "{e}");
    }

    #[tokio::test]
    async fn timeout_after_two_attempts() {
        let silent = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let p = silent.local_addr().unwrap().port();
        let e = access_request("127.0.0.1", p, &req(), Duration::from_millis(100))
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(
            e,
            format!(
                "RADIUS authentication failed for 127.0.0.1:{p}: RADIUS request timeout after 2 attempts"
            )
        );
    }
}
