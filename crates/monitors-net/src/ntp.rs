//! Monitor type `ntp`. Upstream: `server/monitor-types/ntp.js` (NTPv3 client over UDP).
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use tokio::net::UdpSocket;

use crate::common::{self, cfg_num_or};

pub struct Ntp;

const NTP_EPOCH_OFFSET_MS: f64 = 2_208_988_800_000.0;

#[derive(Debug, Clone, PartialEq)]
pub struct NtpResult {
    pub leap_indicator: u8,
    pub stratum: u8,
    pub root_dispersion: f64,
    pub refid: String,
    pub offset: f64,
    pub round_trip_delay: f64,
}

/// LI=0, VN=3, Mode=3 (client).
pub fn create_packet() -> [u8; 48] {
    let mut p = [0u8; 48];
    p[0] = 0x1b;
    p
}

fn u32_at(buf: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

/// 64-bit NTP timestamp -> milliseconds since the NTP epoch.
pub fn read_timestamp(buf: &[u8], off: usize) -> f64 {
    f64::from(u32_at(buf, off)) * 1000.0
        + f64::from(u32_at(buf, off + 4)) * 1000.0 / 4_294_967_296.0
}

/// `t1`/`t4`: client send/receive times in ms since the NTP epoch.
pub fn parse_response(msg: &[u8], t1: f64, t4: f64) -> anyhow::Result<NtpResult> {
    if msg.len() < 48 {
        anyhow::bail!(
            "Invalid NTP response: expected 48+ bytes, got {}",
            msg.len()
        );
    }
    let stratum = msg[1];
    let refid = if stratum <= 1 {
        String::from_utf8_lossy(&msg[12..16])
            .replace('\0', "")
            .trim()
            .to_string()
    } else {
        format!("{}.{}.{}.{}", msg[12], msg[13], msg[14], msg[15])
    };
    let t2 = read_timestamp(msg, 32);
    let t3 = read_timestamp(msg, 40);
    Ok(NtpResult {
        leap_indicator: (msg[0] >> 6) & 0x03,
        stratum,
        root_dispersion: f64::from(u32_at(msg, 8)) / 65536.0 * 1000.0,
        refid,
        offset: ((t2 - t1) + (t3 - t4)) / 2.0,
        round_trip_delay: (t4 - t1) - (t3 - t2),
    })
}

fn now_ntp_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64)
        + NTP_EPOCH_OFFSET_MS
}

pub async fn query(
    host: &str,
    port: u16,
    timeout: std::time::Duration,
) -> anyhow::Result<NtpResult> {
    let fut = async {
        let addr = tokio::net::lookup_host((host, port))
            .await
            .ok()
            .and_then(|mut a| a.next())
            .ok_or_else(|| anyhow::anyhow!("DNS lookup failed for {host}"))?;
        let bind = if addr.is_ipv6() {
            "[::]:0"
        } else {
            "0.0.0.0:0"
        };
        let sock = UdpSocket::bind(bind)
            .await
            .map_err(|e| anyhow::anyhow!("UDP socket error: {e}"))?;
        let t1 = now_ntp_ms();
        sock.send_to(&create_packet(), addr)
            .await
            .map_err(|e| anyhow::anyhow!("Failed to send NTP request: {e}"))?;
        let mut buf = [0u8; 512];
        let (n, _) = sock
            .recv_from(&mut buf)
            .await
            .map_err(|e| anyhow::anyhow!("UDP socket error: {e}"))?;
        parse_response(&buf[..n], t1, now_ntp_ms())
    };
    tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| anyhow::anyhow!("NTP request timed out"))?
}

/// Thresholds: (stratum, offset ms, root dispersion ms). `Err` is the DOWN message.
pub fn evaluate(r: &NtpResult, thresholds: (f64, f64, f64)) -> Result<String, String> {
    let (stratum_t, offset_t, disp_t) = thresholds;
    let msg = format!(
        "Stratum: {}, RefID: {}, Offset: {:.3}ms, Delay: {:.3}ms, Dispersion: {:.3}ms",
        r.stratum, r.refid, r.offset, r.round_trip_delay, r.root_dispersion
    );
    let n = common::js_number;
    if r.stratum == 16 {
        return Err("NTP server is unsynchronized (stratum 16)".into());
    }
    if f64::from(r.stratum) >= stratum_t {
        return Err(format!(
            "Stratum {} meets or exceeds threshold {}",
            r.stratum,
            n(stratum_t)
        ));
    }
    if r.offset.abs() >= offset_t {
        return Err(format!(
            "Time offset {:.3}ms exceeds threshold {}ms",
            r.offset,
            n(offset_t)
        ));
    }
    if r.root_dispersion >= disp_t {
        return Err(format!(
            "Root dispersion {:.3}ms exceeds threshold {}ms",
            r.root_dispersion,
            n(disp_t)
        ));
    }
    Ok(msg)
}

#[async_trait]
impl MonitorType for Ntp {
    fn id(&self) -> &'static str {
        "ntp"
    }
    fn name(&self) -> &'static str {
        "NTP"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::number("ntpStratumThreshold", "Stratum Threshold")
                .default_value(5)
                .help("DOWN when the server stratum is at or above this value (1-15)."),
            Field::number("ntpTimeOffsetThreshold", "Time Offset Threshold (ms)")
                .default_value(1000)
                .help("DOWN when the absolute clock offset reaches this many milliseconds."),
            Field::number(
                "ntpRootDispersionThreshold",
                "Root Dispersion Threshold (ms)",
            )
            .default_value(500)
            .help("DOWN when the root dispersion reaches this many milliseconds."),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let m = &ctx.monitor;
        let host = common::hostname(m)?;
        let port = m
            .port
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p != 0)
            .unwrap_or(123);
        let timeout =
            std::time::Duration::from_secs_f64(if m.timeout > 0.0 { m.timeout } else { 10.0 });
        let start = Instant::now();
        let r = query(host, port, timeout).await?;
        let ping = common::elapsed_ms(start);
        let cfg = &m.config;
        let thresholds = (
            cfg_num_or(cfg, "ntpStratumThreshold", 5.0),
            cfg_num_or(cfg, "ntpTimeOffsetThreshold", 1000.0),
            cfg_num_or(cfg, "ntpRootDispersionThreshold", 500.0),
        );
        let msg = evaluate(&r, thresholds).map_err(anyhow::Error::msg)?;
        Ok(CheckResult::up(msg, Some(ping)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ported from upstream test/backend-test/test-ntp.js
    #[test]
    fn packet_and_timestamps() {
        let p = create_packet();
        assert_eq!(p.len(), 48);
        assert_eq!(p[0], 0x1b);
        assert!(p[1..].iter().all(|b| *b == 0));
        let mut buf = [0u8; 8];
        buf[3] = 1;
        assert_eq!(read_timestamp(&buf, 0), 1000.0);
        let buf = [0, 0, 0, 0, 0x80, 0, 0, 0];
        assert_eq!(read_timestamp(&buf, 0), 500.0);
    }

    fn packet(stratum: u8) -> [u8; 48] {
        let mut msg = [0u8; 48];
        msg[0] = 0x1c;
        msg[1] = stratum;
        msg[8..12].copy_from_slice(&0x0000_8000u32.to_be_bytes());
        msg[12..16].copy_from_slice(&[192, 168, 1, 1]);
        msg[32..36].copy_from_slice(&3_912_710_400u32.to_be_bytes());
        msg[40..44].copy_from_slice(&3_912_710_400u32.to_be_bytes());
        msg[44..48].copy_from_slice(&4_294_967u32.to_be_bytes());
        msg
    }

    #[test]
    fn parses_fields() {
        let t1 = 3_912_710_400.0 * 1000.0;
        let r = parse_response(&packet(2), t1, t1 + 50.0).unwrap();
        assert_eq!(
            (r.stratum, r.leap_indicator, r.refid.as_str()),
            (2, 0, "192.168.1.1")
        );
        assert!((r.root_dispersion - 500.0).abs() < 0.1);

        let mut gps = packet(1);
        gps[12..16].copy_from_slice(b"GPS\0");
        assert_eq!(parse_response(&gps, t1, t1 + 10.0).unwrap().refid, "GPS");

        let err = parse_response(&[0u8; 20], 0.0, 0.0)
            .unwrap_err()
            .to_string();
        assert!(err.contains("expected 48+ bytes"));
    }

    fn result(stratum: u8, offset: f64, disp: f64) -> NtpResult {
        NtpResult {
            leap_indicator: 0,
            stratum,
            root_dispersion: disp,
            refid: "GPS".into(),
            offset,
            round_trip_delay: 3.0,
        }
    }

    #[test]
    fn thresholds() {
        let t = (5.0, 1000.0, 500.0);
        assert_eq!(
            evaluate(&result(16, 0.0, 0.0), t),
            Err("NTP server is unsynchronized (stratum 16)".into())
        );
        assert_eq!(
            evaluate(&result(3, 0.0, 0.0), (2.0, 1000.0, 500.0)),
            Err("Stratum 3 meets or exceeds threshold 2".into())
        );
        assert_eq!(
            evaluate(&result(2, 150.0, 0.0), (5.0, 100.0, 500.0)),
            Err("Time offset 150.000ms exceeds threshold 100ms".into())
        );
        assert_eq!(
            evaluate(&result(2, 0.0, 60.0), (5.0, 1000.0, 50.0)),
            Err("Root dispersion 60.000ms exceeds threshold 50ms".into())
        );
        assert_eq!(
            evaluate(&result(2, 1.5, 10.2), t),
            Ok(
                "Stratum: 2, RefID: GPS, Offset: 1.500ms, Delay: 3.000ms, Dispersion: 10.200ms"
                    .into()
            )
        );
    }

    #[tokio::test]
    async fn queries_local_server() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let addr = server.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buf = [0u8; 48];
            if let Ok((_, peer)) = server.recv_from(&mut buf).await {
                let mut reply = packet(1);
                reply[12..16].copy_from_slice(b"GPS\0");
                let _ = server.send_to(&reply, peer).await;
            }
        });
        let r = query("127.0.0.1", addr.port(), std::time::Duration::from_secs(2))
            .await
            .unwrap();
        assert_eq!((r.stratum, r.refid.as_str()), (1, "GPS"));
    }
}
