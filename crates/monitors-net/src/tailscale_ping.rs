//! Monitor type `tailscale-ping`. Upstream: `server/monitor-types/tailscale-ping.js`
//! (runs `tailscale ping --c 1 <host>` and parses its output).
use std::process::Stdio;
use std::time::Duration;

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};

use crate::common;

pub struct TailscalePing;

/// Parsed output: `Ok(ping ms)` on a pong, `Err(msg)` otherwise.
pub fn parse_output(output: &str) -> Result<f64, String> {
    for line in output.split('\n') {
        if line.contains("pong from") {
            let time = line
                .split(" in ")
                .nth(1)
                .and_then(|t| t.split(' ').next())
                .unwrap_or("");
            let digits: String = time.chars().take_while(char::is_ascii_digit).collect();
            return digits
                .parse::<f64>()
                .map_err(|_| format!("Unexpected output: \"{line}\""));
        } else if line.contains("timed out") {
            return Err(format!("Ping timed out: \"{line}\""));
        } else if line.contains("no matching peer") {
            return Err(format!(
                "Nonexistant or inaccessible due to ACLs: \"{line}\""
            ));
        } else if line.contains("is local Tailscale IP") {
            return Err(format!(
                "Tailscale only works if used on other machines: \"{line}\""
            ));
        } else if !line.is_empty() {
            return Err(format!("Unexpected output: \"{line}\""));
        }
    }
    Err("No output from Tailscale ping".into())
}

async fn run(host: &str, interval: i32) -> Result<String, String> {
    let timeout = Duration::from_secs_f64(f64::from(interval.max(1)) * 0.8);
    let mut cmd = tokio::process::Command::new("tailscale");
    // --until-direct=false: newer tailscale exits non-zero after a relayed (DERP) pong otherwise
    cmd.args(["ping", "--c", "1", "--until-direct=false", host])
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let out = tokio::time::timeout(timeout, cmd.output())
        .await
        .map_err(|_| format!("Command failed: tailscale ping --c 1 {host} (timed out)"))?
        .map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err(format!(
            "Command failed: tailscale ping --c 1 {host}\n{}",
            String::from_utf8_lossy(&out.stderr)
        ));
    }
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    if stdout.is_empty() {
        return Err("No output from Tailscale ping".into());
    }
    Ok(stdout)
}

#[async_trait]
impl MonitorType for TailscalePing {
    fn id(&self) -> &'static str {
        "tailscale-ping"
    }
    fn name(&self) -> &'static str {
        "Tailscale Ping"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let host = common::safe_cli_host(common::hostname(&ctx.monitor)?)?;
        // upstream interpolates the Error object, hence the "Error: " prefix
        let ping = match run(host, ctx.monitor.interval).await {
            Ok(out) => parse_output(&out),
            Err(e) => Err(e),
        }
        .map_err(|e| anyhow::anyhow!("Error checking Tailscale ping: Error: {e}"))?;
        Ok(CheckResult::up("OK", Some(ping)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ported from upstream test/backend-test/monitors/test-tailscale-ping.js
    #[test]
    fn parsing() {
        assert_eq!(parse_output("pong from peer in 42 ms\n"), Ok(42.0));
        assert_eq!(
            parse_output("pong from host (100.64.0.2) via DERP(fra) in 105ms\n"),
            Ok(105.0)
        );
        assert!(parse_output("ping timed out\n").is_err_and(|e| e.starts_with("Ping timed out")));
        assert!(
            parse_output("something else\n").is_err_and(|e| e.starts_with("Unexpected output"))
        );
    }
}
