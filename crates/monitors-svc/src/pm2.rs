//! Monitor type `pm2`. Upstream: server/monitor-types/pm2.js, server/util/pm2.js.
use std::time::Duration;

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use serde_json::Value;

use crate::util::{cfg_str, truncate_output};

pub struct Pm2;

#[derive(Debug, PartialEq)]
struct Process {
    id: String,
    name: String,
    status: String,
}

/// Normalise `pm2 jlist` output like upstream `getPM2ProcessList`.
fn parse_jlist(stdout: &str, stderr: &str) -> anyhow::Result<Vec<Process>> {
    let parsed: Value = serde_json::from_str(stdout).map_err(|_| {
        let e = truncate_output(stderr);
        anyhow::anyhow!(
            "{}",
            if e.is_empty() {
                "Unable to parse PM2 process list output.".into()
            } else {
                e
            }
        )
    })?;
    let Value::Array(items) = parsed else {
        anyhow::bail!("Unexpected PM2 process list output.")
    };
    Ok(items
        .iter()
        .filter_map(|item| {
            let id = item
                .get("pm_id")
                .filter(|v| !v.is_null())
                .map(crate::util::js_string);
            let name = item
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(String::from);
            let status = item
                .pointer("/pm2_env/status")
                .filter(|v| !v.is_null())
                .map(|v| crate::util::js_string(v).to_lowercase())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "unknown".into());
            match (id, name) {
                (None, None) => None,
                (id, name) => Some(Process {
                    id: id.clone().or_else(|| name.clone()).unwrap_or_default(),
                    name: name.or(id).unwrap_or_default(),
                    status,
                }),
            }
        })
        .collect())
}

fn evaluate(list: &[Process], name: &str) -> anyhow::Result<String> {
    let Some(entry) = list.iter().find(|p| p.name == name || p.id == name) else {
        anyhow::bail!("PM2 process '{name}' was not found.")
    };
    if entry.status == "online" {
        Ok(format!("PM2 process '{name}' is online."))
    } else {
        anyhow::bail!("PM2 process '{name}' is {}.", entry.status)
    }
}

async fn jlist() -> anyhow::Result<Vec<Process>> {
    let cmd = if cfg!(windows) { "pm2.cmd" } else { "pm2" };
    let out = tokio::time::timeout(
        Duration::from_secs(5),
        tokio::process::Command::new(cmd)
            .arg("jlist")
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| anyhow::anyhow!("Unable to query PM2 process list (ETIMEDOUT)."))?
    .map_err(|e| anyhow::anyhow!("Unable to query PM2 process list ({e})."))?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() {
        let details = truncate_output(&stderr);
        let details = if details.is_empty() {
            out.status.to_string()
        } else {
            details
        };
        anyhow::bail!("Unable to query PM2 process list ({details}).");
    }
    parse_jlist(&String::from_utf8_lossy(&out.stdout), &stderr)
}

/// Names of the processes PM2 knows (upstream `getPM2ProcessList`, for the process picker).
pub async fn process_list() -> anyhow::Result<Vec<String>> {
    Ok(jlist().await?.into_iter().map(|p| p.name).collect())
}

#[async_trait]
impl MonitorType for Pm2 {
    fn id(&self) -> &'static str {
        "pm2"
    }
    fn name(&self) -> &'static str {
        "PM2"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("systemServiceName", "PM2 Process")
                .required()
                .help("Name or id of the PM2 process."),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let name = cfg_str(&ctx.monitor, "systemServiceName")
            .trim()
            .to_string();
        let start = std::time::Instant::now();
        let msg = evaluate(&jlist().await?, &name)?;
        Ok(CheckResult::up(msg, Some(crate::util::elapsed_ms(start))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn list(status: &str, id: u32) -> Vec<Process> {
        parse_jlist(
            &format!(r#"[{{"pm_id":{id},"name":"api","pm2_env":{{"status":"{status}"}}}}]"#),
            "",
        )
        .unwrap()
    }

    #[test]
    fn online_process_is_up() {
        assert!(
            evaluate(&list("online", 0), "api")
                .unwrap()
                .contains("online")
        );
    }

    #[test]
    fn matches_by_name_when_pm_id_changes() {
        assert!(
            evaluate(&list("online", 7), "api")
                .unwrap()
                .contains("online")
        );
        assert!(evaluate(&list("online", 7), "7").is_ok());
    }

    #[test]
    fn stopped_process_is_down() {
        assert_eq!(
            evaluate(&list("stopped", 0), "api")
                .unwrap_err()
                .to_string(),
            "PM2 process 'api' is stopped."
        );
        assert_eq!(
            evaluate(&list("online", 0), "web").unwrap_err().to_string(),
            "PM2 process 'web' was not found."
        );
    }

    #[test]
    fn jlist_edge_cases() {
        assert_eq!(
            parse_jlist("{}", "").unwrap_err().to_string(),
            "Unexpected PM2 process list output."
        );
        assert_eq!(
            parse_jlist("nope", "").unwrap_err().to_string(),
            "Unable to parse PM2 process list output."
        );
        let l = parse_jlist(r#"[{"name":"x"},{}]"#, "").unwrap();
        assert_eq!(
            l,
            vec![Process {
                id: "x".into(),
                name: "x".into(),
                status: "unknown".into()
            }]
        );
    }
}
