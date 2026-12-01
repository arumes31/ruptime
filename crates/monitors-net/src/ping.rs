//! Monitor type `ping`. Upstream: `server/monitor-types/ping.js` + `server/modules/ping`.
//!
//! Like upstream, this runs the system `ping` binary and parses its output: unprivileged ICMP
//! sockets are not available everywhere (Linux needs `net.ipv4.ping_group_range`, Windows
//! needs raw sockets), while the system binary works out of the box. Output is decoded as
//! lossy UTF-8; the parser only relies on digits, `=`, `<`, `(`, `:` and "ms", so localised
//! Windows output still parses.
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};

use crate::common::{self, cfg_bool, cfg_num_or};

pub struct Ping;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Platform {
    Linux,
    Mac,
    Windows,
}

impl Platform {
    fn current() -> Self {
        if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::Mac
        } else {
            Platform::Linux
        }
    }
}

pub struct PingOptions {
    pub count: u32,
    pub numeric: bool,
    pub size: u32,
    /// Seconds before ping stops regardless of packets sent.
    pub deadline: u32,
    /// Seconds to wait for each reply.
    pub timeout: u32,
}

/// Command arguments as the upstream builders produce them.
pub fn command_args(p: Platform, target: &str, v6: bool, o: &PingOptions) -> Vec<String> {
    let mut a: Vec<String> = vec![];
    match p {
        Platform::Linux | Platform::Mac => {
            if o.numeric {
                a.push("-n".into());
            }
            // ping6 has no per-reply timeout; the deadline bounds it instead (always set here)
            if !v6 {
                let w = if p == Platform::Mac {
                    o.timeout * 1000
                } else {
                    o.timeout
                };
                a.extend(["-W".into(), w.to_string()]);
            }
            // macOS ping6 takes its deadline as -X (-t there lists node types)
            let deadline_flag = match (p, v6) {
                (Platform::Mac, true) => "-X",
                (Platform::Mac, false) => "-t",
                _ => "-w",
            };
            a.extend([
                deadline_flag.into(),
                o.deadline.to_string(),
                "-c".into(),
                o.count.to_string(),
            ]);
            a.extend(["-s".into(), o.size.to_string()]);
        }
        Platform::Windows => {
            if !o.numeric {
                a.push("-a".into());
            }
            a.extend([
                "-w".into(),
                (o.timeout * 1000).to_string(),
                "-n".into(),
                o.count.to_string(),
            ]);
            a.extend(["-l".into(), o.size.to_string()]);
        }
    }
    a.push(target.into());
    a
}

fn first_number(s: &str) -> Option<f64> {
    let start = s.find(|c: char| c.is_ascii_digit() || c == '.')?;
    let rest = &s[start..];
    let end = rest
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(rest.len());
    rest[..end].parse().ok()
}

/// Reply times (ms) from Linux/macOS/BusyBox output. With `verify_reply_address`
/// (the Linux default, an upstream patch) replies from another address are ignored.
fn parse_unix(output: &str, verify_reply_address: bool) -> Vec<f64> {
    let mut lines = output.lines().map(str::trim_end).filter(|l| !l.is_empty());
    let Some(header) = lines.next() else {
        return vec![];
    };
    let numeric_host = header
        .split_once('(')
        .and_then(|(_, rest)| rest.split_once(')'))
        .map(|(h, _)| h.to_string())
        .or_else(|| {
            header.split(' ').nth(2).map(|t| {
                t.trim_matches(|c| c == '(' || c == ')' || c == ':')
                    .to_string()
            })
        })
        .unwrap_or_default();
    let mut times = vec![];
    for line in lines {
        if line.contains("---") {
            break;
        }
        if line.matches('=').count() >= 3 {
            let from_target = line.contains(&format!(" {numeric_host}: "))
                || line.contains(&format!(" ({numeric_host}): "));
            if !verify_reply_address || from_target {
                static TIME: LazyLock<regex::Regex> = LazyLock::new(|| {
                    regex::Regex::new(r"([0-9.]+) *ms")
                        .unwrap_or_else(|_| unreachable!("static regex"))
                });
                if let Some(t) = TIME.captures(line).and_then(|c| c[1].parse().ok()) {
                    times.push(t);
                }
            }
        }
    }
    times
}

/// Reply times (ms) from Windows `ping.exe` output (any language).
fn parse_windows(output: &str, packet_size: u32) -> Vec<f64> {
    let mut times = vec![];
    for line in output
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.is_empty())
        .skip(1)
    {
        if line.ends_with(':') {
            break;
        }
        let tokens: Vec<&str> = line.split(' ').collect();
        let fields: Vec<&str> = tokens
            .iter()
            .copied()
            .filter(|t| t.contains('=') || t.contains('<'))
            .collect();
        if fields.len() >= 3 {
            let size_token = format!("={packet_size}");
            let idx = fields
                .iter()
                .position(|f| f.contains(&size_token))
                .map_or(0, |i| i + 1);
            if let Some(t) = fields.get(idx).and_then(|f| first_number(f)) {
                times.push(t);
            }
        } else if !fields.is_empty() {
            // IPv6 reply: "Reply from ::1: time<1ms" (French adds a space before "ms")
            let time = tokens.iter().enumerate().find_map(|(i, t)| {
                let is_field = t.contains('=') || t.contains('<');
                let with_ms = t.contains("ms") || tokens.get(i + 1) == Some(&"ms");
                if is_field && with_ms {
                    first_number(t)
                } else {
                    None
                }
            });
            times.extend(time);
        }
    }
    times
}

pub fn parse(p: Platform, output: &str, packet_size: u32) -> Vec<f64> {
    match p {
        Platform::Windows => parse_windows(output, packet_size),
        Platform::Linux => parse_unix(output, true),
        Platform::Mac => parse_unix(output, false),
    }
}

/// `new URL("http://" + host).hostname` without brackets (also converts IDN to punycode).
fn normalize_host(host: &str) -> String {
    url::Url::parse(&format!("http://{host}"))
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| h.trim_start_matches('[').trim_end_matches(']').to_string())
        })
        .unwrap_or_else(|| host.to_string())
}

/// The ping executable, as upstream's builder factory picks it.
fn executable(p: Platform, v6: bool) -> String {
    match p {
        Platform::Mac if v6 => "/sbin/ping6".into(),
        Platform::Mac => "/sbin/ping".into(),
        Platform::Windows => std::env::var("SystemRoot")
            .map(|root| format!(r"{root}\system32\ping.exe"))
            .unwrap_or_else(|_| "ping".into()),
        // iputils/busybox ping handles IPv6 itself
        Platform::Linux => "ping".into(),
    }
}

/// Ping and return the first reply time in ms.
pub async fn ping(host: &str, o: &PingOptions) -> anyhow::Result<f64> {
    let target = normalize_host(host);
    let target = common::safe_cli_host(&target)?;
    let platform = Platform::current();
    let v6 = target.parse::<std::net::Ipv6Addr>().is_ok();
    let mut cmd = tokio::process::Command::new(executable(platform, v6));
    cmd.args(command_args(platform, target, v6, o))
        .env("LANG", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let limit = Duration::from_secs(u64::from(o.deadline.max(o.timeout)) + 5);
    let out = tokio::time::timeout(limit, cmd.output())
        .await
        .map_err(|_| anyhow::anyhow!("ping timed out"))?
        .map_err(|e| anyhow::anyhow!("Failed to run ping: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout);
    match parse(platform, &stdout, o.size).first() {
        Some(t) => Ok(*t),
        None => {
            let text = if stdout.trim().is_empty() {
                String::from_utf8_lossy(&out.stderr)
            } else {
                stdout
            };
            anyhow::bail!("{}", text.trim())
        }
    }
}

#[async_trait]
impl MonitorType for Ping {
    fn id(&self) -> &'static str {
        "ping"
    }
    fn name(&self) -> &'static str {
        "Ping"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::number("ping_count", "Max Packets")
                .default_value(3)
                .help("Number of packets to send before stopping (1-100)"),
            Field::bool("ping_numeric", "Numeric Output")
                .default_value(true)
                .help("If checked, IP addresses will be output instead of symbolic hostnames"),
            Field::number("packetSize", "Packet Size")
                .default_value(56)
                .help("1-65500 bytes"),
            Field::number("ping_per_request_timeout", "Per-Ping Timeout")
                .default_value(2)
                .help("Maximum time in seconds to wait for each response (1-60)"),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let m = &ctx.monitor;
        let cfg = &m.config;
        let host = common::hostname(m)?;
        let clamp = |v: f64, lo: f64, hi: f64| v.clamp(lo, hi) as u32;
        let o = PingOptions {
            count: clamp(cfg_num_or(cfg, "ping_count", 1.0), 1.0, 100.0),
            numeric: !cfg.contains_key("ping_numeric") || cfg_bool(cfg, "ping_numeric"),
            size: clamp(cfg_num_or(cfg, "packetSize", 56.0), 1.0, 65500.0),
            deadline: clamp(if m.timeout > 0.0 { m.timeout } else { 10.0 }, 1.0, 300.0),
            timeout: clamp(cfg_num_or(cfg, "ping_per_request_timeout", 2.0), 1.0, 60.0),
        };
        let t = ping(host, &o).await?;
        Ok(CheckResult::up("", Some(t)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Fixtures from upstream test/backend-test/test-ping-parser.js
    const MACOS_NORMAL: &str = "PING google.com (172.217.24.46): 56 data bytes
64 bytes from 172.217.24.46: icmp_seq=0 ttl=54 time=5.371 ms
64 bytes from 172.217.24.46: icmp_seq=1 ttl=54 time=4.269 ms

--- google.com ping statistics ---
2 packets transmitted, 2 packets received, 0.0% packet loss
round-trip min/avg/max/stddev = 4.269/4.820/5.371/0.551 ms";
    const BUSYBOX_IPV6: &str = "PING 2606:4700:4700::1111 (2606:4700:4700::1111): 56 data bytes
64 bytes from 2606:4700:4700::1111: seq=0 ttl=57 time=0.672 ms

--- 2606:4700:4700::1111 ping statistics ---
1 packets transmitted, 1 packets received, 0.0% packet loss
round-trip min/avg/max/stddev = 0.672/0.672/0.672/nan ms";
    const BUSYBOX_LOOPBACK: &str = "PING ::1 (::1): 56 data bytes
64 bytes from ::1: seq=0 ttl=64 time=0.042 ms

--- ::1 ping statistics ---
1 packets transmitted, 1 packets received, 0% packet loss
round-trip min/avg/max = 0.042/0.042/0.042 ms";
    const LINUX_TARGET: &str = "PING 8.8.8.8 (8.8.8.8) 56(84) bytes of data.
64 bytes from 8.8.8.8: icmp_seq=1 ttl=117 time=1.000 ms

--- 8.8.8.8 ping statistics ---
1 packets transmitted, 1 received, 0% packet loss, time 0ms
rtt min/avg/max/mdev = 1.000/1.000/1.000/0.000 ms";
    const LINUX_NAMED_REPLY: &str = "PING google.com (142.251.29.102) 56(84) bytes of data.
64 bytes from uv-in-f102.1e100.net (142.251.29.102): icmp_seq=1 ttl=110 time=9.16 ms

--- google.com ping statistics ---
1 packets transmitted, 1 received, 0% packet loss, time 0ms
rtt min/avg/max/mdev = 9.162/9.162/9.162/0.000 ms";
    const LINUX_IPV6_TARGET: &str = "PING 2606:4700:4700::1111(2606:4700:4700::1111) 56 data bytes
64 bytes from 2606:4700:4700::1111: icmp_seq=1 ttl=57 time=0.672 ms

--- 2606:4700:4700::1111 ping statistics ---
1 packets transmitted, 1 received, 0% packet loss, time 0ms
rtt min/avg/max/mdev = 0.672/0.672/0.672/0.000 ms";
    const LINUX_DIFFERENT_ADDRESS: &str = "PING 192.168.178.1 (192.168.178.1) 56(84) bytes of data.
64 bytes from 192.168.178.8: icmp_seq=1 ttl=64 time=0.578 ms (DIFFERENT ADDRESS!)
64 bytes from 192.168.178.8: icmp_seq=2 ttl=64 time=0.348 ms (DIFFERENT ADDRESS!)

--- 192.168.178.1 ping statistics ---
2 packets transmitted, 2 received, 0% packet loss, time 1000ms
rtt min/avg/max/mdev = 0.348/0.463/0.578/0.115 ms";
    const LINUX_PREFIX_OF_TARGET: &str = "PING 8.8.8.8 (8.8.8.8) 56(84) bytes of data.
64 bytes from 8.8.8.80: icmp_seq=1 ttl=64 time=1.000 ms

--- 8.8.8.8 ping statistics ---
1 packets transmitted, 1 received, 0% packet loss, time 0ms
rtt min/avg/max/mdev = 1.000/1.000/1.000/0.000 ms";
    const WINDOWS: &str = "Pinging www.some-domain.com [127.0.0.1] with 32 bytes of
Reply from 127.0.0.1: bytes=32 time=564ms TTL=237
Reply from 127.0.0.1: bytes=32 time=555ms TTL=237

Ping statistics for 127.0.0.1:
   Packets: Sent = 2, Received = 2, Lost = 0 (0% loss)
   Approximate round trip times in milli-seconds:
      Minimum = 555ms, Maximum = 564ms, Average = 559ms";
    const WINDOWS_DE: &str = "Ping wird ausgeführt für 127.0.0.1 mit 32 Bytes Daten:
Antwort von 127.0.0.1: Bytes=32 Zeit<1ms TTL=128

Ping-Statistik für 127.0.0.1:
    Pakete: Gesendet = 1, Empfangen = 1, Verloren = 0";
    const WINDOWS_V6: &str = "Pinging ::1 with 32 bytes of data:
Reply from ::1: time<1ms

Ping statistics for ::1:";

    fn first(p: Platform, out: &str, size: u32) -> Option<f64> {
        parse(p, out, size).first().copied()
    }

    #[test]
    fn unix_outputs() {
        assert_eq!(first(Platform::Mac, MACOS_NORMAL, 56), Some(5.371));
        assert_eq!(first(Platform::Linux, BUSYBOX_IPV6, 56), Some(0.672));
        assert_eq!(first(Platform::Linux, BUSYBOX_LOOPBACK, 56), Some(0.042));
        assert_eq!(first(Platform::Linux, LINUX_TARGET, 56), Some(1.0));
        assert_eq!(first(Platform::Linux, LINUX_NAMED_REPLY, 56), Some(9.16));
        assert_eq!(first(Platform::Linux, LINUX_IPV6_TARGET, 56), Some(0.672));
    }

    #[test]
    fn linux_rejects_replies_from_other_addresses() {
        assert_eq!(first(Platform::Linux, LINUX_DIFFERENT_ADDRESS, 56), None);
        assert_eq!(first(Platform::Linux, LINUX_PREFIX_OF_TARGET, 56), None);
        // macOS ping never reports other addresses, so its parser does not check
        assert_eq!(
            first(Platform::Mac, LINUX_DIFFERENT_ADDRESS, 56),
            Some(0.578)
        );
    }

    #[test]
    fn windows_outputs() {
        assert_eq!(first(Platform::Windows, WINDOWS, 32), Some(564.0));
        assert_eq!(first(Platform::Windows, WINDOWS_DE, 32), Some(1.0));
        assert_eq!(first(Platform::Windows, WINDOWS_V6, 32), Some(1.0));
        assert_eq!(
            first(
                Platform::Windows,
                "Ping request could not find host x.\n",
                32
            ),
            None
        );
    }

    #[test]
    fn builder_args() {
        let o = PingOptions {
            count: 1,
            numeric: true,
            size: 56,
            deadline: 10,
            timeout: 2,
        };
        let linux = command_args(Platform::Linux, "1.1.1.1", false, &o);
        assert_eq!(
            linux,
            [
                "-n", "-W", "2", "-w", "10", "-c", "1", "-s", "56", "1.1.1.1"
            ]
        );
        // GNU inetutils ping6 rejects -W
        assert!(!command_args(Platform::Linux, "::1", true, &o).contains(&"-W".to_string()));
        let mac = command_args(Platform::Mac, "::1", true, &o);
        assert_eq!(mac[mac.iter().position(|a| a == "-X").unwrap() + 1], "10");
        let mac4 = command_args(Platform::Mac, "1.1.1.1", false, &o);
        assert_eq!(mac4[mac4.iter().position(|a| a == "-t").unwrap() + 1], "10");
        let win = command_args(Platform::Windows, "host", false, &o);
        assert_eq!(win, ["-w", "2000", "-n", "1", "-l", "56", "host"]);
    }

    #[test]
    fn host_normalisation() {
        assert_eq!(
            normalize_host("[2606:4700:4700::1111]"),
            "2606:4700:4700::1111"
        );
        assert_eq!(normalize_host("münchen.de"), "xn--mnchen-3ya.de");
        assert_eq!(normalize_host("example.com"), "example.com");
        assert!(common::safe_cli_host("-f").is_err());
    }
}
