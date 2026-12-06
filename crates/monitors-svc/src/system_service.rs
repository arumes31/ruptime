//! Monitor type `system-service`. Upstream: server/monitor-types/system-service.js.
use std::time::Duration;

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use tokio::process::Command;

use crate::util::{cfg_str, truncate_output};

pub struct SystemService;

fn valid_linux_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-@".contains(c))
}

fn valid_windows_name(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

struct Output {
    ok: bool,
    stdout: String,
    stderr: String,
}

async fn exec(cmd: &str, args: &[&str]) -> anyhow::Result<Output> {
    let out = tokio::time::timeout(
        Duration::from_secs(5),
        Command::new(cmd).args(args).kill_on_drop(true).output(),
    )
    .await
    .map_err(|_| anyhow::anyhow!("Command timed out"))?;
    Ok(match out {
        Ok(o) => Output {
            ok: o.status.success(),
            stdout: String::from_utf8_lossy(&o.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&o.stderr).into_owned(),
        },
        Err(e) => Output {
            ok: false,
            stdout: String::new(),
            stderr: e.to_string(),
        },
    })
}

async fn check_linux(name: &str) -> anyhow::Result<String> {
    if !valid_linux_name(name) {
        anyhow::bail!("Invalid service name. Please use the internal Service Name (no spaces).");
    }
    let out = exec("systemctl", &["is-active", "--", name]).await?;
    if !out.ok {
        let text = truncate_output(if out.stderr.trim().is_empty() {
            &out.stdout
        } else {
            &out.stderr
        });
        anyhow::bail!(
            "{}",
            if text.is_empty() {
                format!("Service '{name}' is not running.")
            } else {
                text
            }
        );
    }
    Ok(format!("Service '{name}' is running."))
}

async fn check_windows(name: &str) -> anyhow::Result<String> {
    if !valid_windows_name(name) {
        anyhow::bail!(
            "Invalid service name. Only alphanumeric characters and '.', '_', '-' are allowed."
        );
    }
    let script = format!("(Get-Service -Name '{}').Status", name.replace('\'', "''"));
    let out = exec(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", &script],
    )
    .await?;
    if !out.ok || !out.stderr.trim().is_empty() {
        anyhow::bail!("Service '{name}' is not running/found.");
    }
    let status = truncate_output(&out.stdout);
    if status == "Running" {
        Ok(format!("Service '{name}' is running."))
    } else {
        anyhow::bail!("Service '{name}' is {status}.")
    }
}

async fn check_service(name: &str, platform: &str) -> anyhow::Result<String> {
    if name.is_empty() {
        anyhow::bail!("Service Name is required.");
    }
    match platform {
        "windows" => check_windows(name).await,
        "linux" => check_linux(name).await,
        // Node's `process.platform` names, as upstream reports them.
        other => anyhow::bail!(
            "System Service monitoring is not supported on {}",
            match other {
                "macos" => "darwin",
                o => o,
            }
        ),
    }
}

#[async_trait]
impl MonitorType for SystemService {
    fn id(&self) -> &'static str {
        "system-service"
    }
    fn name(&self) -> &'static str {
        "System Service"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("systemServiceName", "Service Name")
                .required()
                .placeholder(if cfg!(windows) { "Dnscache" } else { "nginx" })
                .help(if cfg!(windows) {
                    "Windows service name (not the display name), checked with Get-Service."
                } else {
                    "systemd unit name, checked with `systemctl is-active`."
                }),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let name = cfg_str(&ctx.monitor, "systemServiceName")
            .trim()
            .to_string();
        let start = std::time::Instant::now();
        let msg = check_service(&name, std::env::consts::OS).await?;
        Ok(CheckResult::up(msg, Some(crate::util::elapsed_ms(start))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_validation() {
        assert!(valid_linux_name("getty@tty1.service"));
        assert!(!valid_linux_name("invalid&service;name"));
        assert!(valid_windows_name("Dnscache"));
        assert!(!valid_windows_name("a@b"));
    }

    #[tokio::test]
    async fn invalid_characters_fail_on_linux() {
        let e = check_service("invalid&service;name", "linux")
            .await
            .unwrap_err()
            .to_string();
        assert!(e.starts_with("Invalid service name"));
    }

    #[tokio::test]
    async fn unsupported_platform() {
        let e = check_service("test-service", "macos")
            .await
            .unwrap_err()
            .to_string();
        assert!(e.contains("not supported on darwin"));
        assert_eq!(
            check_service("", "linux").await.unwrap_err().to_string(),
            "Service Name is required."
        );
    }

    #[tokio::test]
    async fn missing_service_is_down() {
        assert!(
            check_service("non-existent-service-12345", std::env::consts::OS)
                .await
                .is_err()
        );
    }
}
