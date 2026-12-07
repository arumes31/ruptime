//! MCP tools beyond upstream's get_info / get_monitors: status checks and monitor configuration for AI
//! assistants. Reads need the "API and MCP" setting; changes also need "Allow changes" (`apiWriteEnabled`).
//! Password-type config fields are masked on read, and the mask is ignored on write.
use anyhow::{anyhow, bail};
use ruptime_core::{FieldKind, Monitor};
use ruptime_state::AppState;
use serde_json::{Value, json};

use crate::{monitors, notifications};

const MASK: &str = "********";

/// (name, description, input schema properties, required, writes)
type Tool = (
    &'static str,
    &'static str,
    fn() -> Value,
    &'static [&'static str],
    bool,
);

fn id_prop() -> Value {
    json!({ "id": { "type": "integer", "description": "Monitor id (see get_monitors)" } })
}

pub(crate) const TOOLS: &[Tool] = &[
    (
        "get_monitor",
        "Full configuration of one monitor. Password fields are masked.",
        id_prop,
        &["id"],
        false,
    ),
    (
        "get_heartbeats",
        "The latest check results of one monitor, newest first: status (0 down, 1 up, 2 pending, 3 maintenance), message, response time.",
        || {
            let mut p = id_prop();
            p["limit"] = json!({ "type": "integer", "minimum": 1, "maximum": 200, "default": 20 });
            p
        },
        &["id"],
        false,
    ),
    (
        "get_uptime",
        "Uptime summary of every monitor (24 h, 30 days, 1 year) and the average response time.",
        || json!({}),
        &[],
        false,
    ),
    (
        "list_monitor_types",
        "Monitor types. Without `type`: ids and names. With `type`: its common columns (url, hostname, port) and the `config` fields a monitor of that type takes.",
        || json!({ "type": { "type": "string", "description": "Type id, e.g. http, dns, ping" } }),
        &[],
        false,
    ),
    (
        "list_notifications",
        "Notification channels (id, name, provider, active, default) to put in a monitor's notificationIds.",
        || json!({}),
        &[],
        false,
    ),
    (
        "create_monitor",
        "Create a monitor. `monitor` uses the get_monitor shape; omitted fields take their defaults (interval 60 s, active). Type-specific settings go in `config` (see list_monitor_types).",
        || json!({ "monitor": { "type": "object", "description": "At least name and type, plus url / hostname / port as the type needs" } }),
        &["monitor"],
        true,
    ),
    (
        "update_monitor",
        "Change a monitor: `changes` holds only the fields to change; `config` keys are merged one by one. Use pause_monitor / resume_monitor for `active`.",
        || {
            let mut p = id_prop();
            p["changes"] = json!({ "type": "object" });
            p
        },
        &["id", "changes"],
        true,
    ),
    (
        "pause_monitor",
        "Pause a monitor (a group pauses its children).",
        id_prop,
        &["id"],
        true,
    ),
    (
        "resume_monitor",
        "Resume a paused monitor.",
        id_prop,
        &["id"],
        true,
    ),
    (
        "delete_monitor",
        "Delete a monitor and its history. A group's children are kept unless deleteChildren is true.",
        || {
            let mut p = id_prop();
            p["deleteChildren"] = json!({ "type": "boolean", "default": false });
            p
        },
        &["id"],
        true,
    ),
];

pub(crate) fn tool_json(t: &Tool) -> Value {
    let (name, description, props, required, writes) = t;
    json!({
        "name": name,
        "description": description,
        "inputSchema": { "type": "object", "properties": props(), "required": required },
        "annotations": { "readOnlyHint": !writes, "destructiveHint": *name == "delete_monitor" },
    })
}

/// Runs one of [`TOOLS`]; `None` for another name.
pub(crate) async fn call(s: &AppState, name: &str, args: &Value) -> Option<anyhow::Result<Value>> {
    let tool = TOOLS.iter().find(|t| t.0 == name)?;
    Some(run(s, tool, args).await)
}

async fn run(s: &AppState, tool: &Tool, args: &Value) -> anyhow::Result<Value> {
    if tool.4
        && ruptime_state::get_setting(&s.db, "apiWriteEnabled").await? != Some(Value::Bool(true))
    {
        bail!(
            "Changes through the API are disabled. Enable \"Allow changes\" under Settings -> General -> API and MCP."
        );
    }
    let id = || {
        args.get("id")
            .and_then(Value::as_i64)
            .ok_or_else(|| anyhow!("`id` (integer) is required"))
    };
    let err = |e: crate::Error| anyhow!("{e}");
    Ok(match tool.0 {
        "get_monitor" => masked(s, monitors::get_one(&s.db, id()?).await.map_err(err)?)?,
        "get_heartbeats" => {
            let limit = args
                .get("limit")
                .and_then(Value::as_i64)
                .unwrap_or(20)
                .clamp(1, 200);
            let beats = monitors::heartbeats(&s.db, id()?, limit, None)
                .await
                .map_err(err)?;
            json!(
                beats
                    .into_iter()
                    .map(|mut b| {
                        b.response = None;
                        b
                    })
                    .collect::<Vec<_>>()
            )
        }
        "get_uptime" => json!(monitors::uptime_all(&s.db).await.map_err(err)?),
        "list_monitor_types" => match args.get("type").and_then(Value::as_str) {
            None => json!(
                s.monitors
                    .iter()
                    .map(|t| {
                        let i = t.info();
                        json!({ "id": i.id, "name": i.name })
                    })
                    .collect::<Vec<_>>()
            ),
            Some(kind) => {
                let t = s
                    .monitors
                    .get(kind)
                    .ok_or_else(|| anyhow!("Unknown monitor type {kind}"))?;
                json!(t.info())
            }
        },
        "list_notifications" => {
            let list = notifications::list(&mut *s.db.acquire().await?)
                .await
                .map_err(err)?;
            json!(list.iter().map(|n| json!({
                "id": n.id, "name": n.name, "provider": n.provider, "active": n.active, "isDefault": n.is_default,
            })).collect::<Vec<_>>())
        }
        "create_monitor" => {
            let mut base = serde_json::to_value(Monitor::default())?;
            merge(
                &mut base,
                args.get("monitor")
                    .ok_or_else(|| anyhow!("`monitor` is required"))?,
            )?;
            let m = monitors::create(s, serde_json::from_value(base)?)
                .await
                .map_err(err)?;
            masked(s, m)?
        }
        "update_monitor" => {
            let id = id()?;
            let old = monitors::get_one(&s.db, id).await.map_err(err)?;
            let active = old.active;
            let mut base = serde_json::to_value(old)?;
            merge(
                &mut base,
                args.get("changes")
                    .ok_or_else(|| anyhow!("`changes` is required"))?,
            )?;
            let mut m: Monitor = serde_json::from_value(base)?;
            m.active = active;
            masked(s, monitors::update(s, id, m).await.map_err(err)?)?
        }
        "pause_monitor" | "resume_monitor" => {
            let id = id()?;
            monitors::set_active(s, id, tool.0 == "resume_monitor")
                .await
                .map_err(err)?;
            json!({ "id": id, "active": tool.0 == "resume_monitor" })
        }
        "delete_monitor" => {
            let id = id()?;
            let children = args
                .get("deleteChildren")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            monitors::remove(s, id, children).await.map_err(err)?;
            json!({ "deleted": id })
        }
        other => bail!("Tool {other} not found"),
    })
}

/// Shallow merge of `changes` into `base`, `config` one level deeper; masked values keep the stored secret.
fn merge(base: &mut Value, changes: &Value) -> anyhow::Result<()> {
    let (Value::Object(base), Value::Object(changes)) = (base, changes) else {
        bail!("expected a JSON object");
    };
    for (k, v) in changes {
        match (k.as_str(), base.get_mut(k), v) {
            ("id" | "pathName" | "createdAt", _, _) => {}
            ("config", Some(Value::Object(cfg)), Value::Object(new)) => {
                for (ck, cv) in new {
                    if cv != MASK {
                        cfg.insert(ck.clone(), cv.clone());
                    }
                }
            }
            _ => {
                base.insert(k.clone(), v.clone());
            }
        }
    }
    Ok(())
}

/// The monitor as JSON with its password-type config fields replaced by [`MASK`].
fn masked(s: &AppState, m: Monitor) -> anyhow::Result<Value> {
    let secrets: Vec<String> = s
        .monitors
        .get(&m.kind)
        .map(|t| {
            t.fields()
                .into_iter()
                .filter(|f| f.kind == FieldKind::Password)
                .map(|f| f.key)
                .collect()
        })
        .unwrap_or_default();
    let mut v = serde_json::to_value(m)?;
    if let Some(Value::Object(cfg)) = v.get_mut("config") {
        for k in secrets {
            if let Some(val) = cfg.get_mut(&k)
                && val.as_str().is_some_and(|s| !s.is_empty())
            {
                *val = json!(MASK);
            }
        }
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn merge_keeps_masked_secrets_and_read_only_fields() {
        let mut base = json!({ "id": 7, "name": "a", "config": { "basic_auth_pass": "s3cret", "method": "GET" } });
        let changes = json!({ "id": 9, "name": "b", "config": { "basic_auth_pass": MASK, "method": "HEAD" } });
        merge(&mut base, &changes).unwrap();
        assert_eq!(
            base,
            json!({ "id": 7, "name": "b", "config": { "basic_auth_pass": "s3cret", "method": "HEAD" } })
        );
        assert!(merge(&mut base, &json!([1])).is_err());
    }

    #[test]
    fn tool_names_are_unique_and_schemas_are_objects() {
        let mut names: Vec<_> = TOOLS.iter().map(|t| t.0).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), TOOLS.len());
        for t in TOOLS {
            assert!(
                tool_json(t)["inputSchema"]["properties"].is_object(),
                "{}",
                t.0
            );
        }
    }
}
