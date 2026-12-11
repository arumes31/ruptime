//! MCP tools beyond upstream's get_info / get_monitors: status checks and monitor configuration for AI
//! assistants. Reads need the MCP setting (`mcpEnabled`); changes also need "Allow changes" (`mcpWriteEnabled`).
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
        "Notification channels (id, name, provider, active, default) to put in a monitor's notification_ids.",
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
        "Change a monitor: `changes` holds only the fields to change; `config` keys are merged one by one. Use pause_monitor / resume_monitor for `active`; fields use the get_monitor (snake_case) names.",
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
pub(crate) async fn call(
    s: &AppState,
    caller: &ruptime_auth::KeyAuth,
    name: &str,
    args: &Value,
) -> Option<anyhow::Result<Value>> {
    let tool = TOOLS.iter().find(|t| t.0 == name)?;
    if tool.4 {
        if let Err(e) = may_write(s, caller).await {
            return Some(Err(e));
        }
        let out = run(s, tool, args).await;
        let target = args.get("id").map(Value::to_string).unwrap_or_default();
        let details = json!({ "keyId": caller.key_id, "ok": out.is_ok() });
        ruptime_auth::audit::record(
            &s.db,
            Some(caller.user_id),
            &format!("API key #{}", caller.key_id),
            &format!("mcp.{name}"),
            &target,
            details,
            None,
        )
        .await;
        return Some(out);
    }
    Some(run(s, tool, args).await)
}

/// Changes need the key's `mcp_write` scope and the "Allow changes" setting.
async fn may_write(s: &AppState, caller: &ruptime_auth::KeyAuth) -> anyhow::Result<()> {
    if ruptime_state::get_setting(&s.db, "mcpWriteEnabled").await? != Some(Value::Bool(true)) {
        bail!("Changes through MCP are disabled. Enable \"Allow changes\" under Settings -> MCP.");
    }
    if !caller.can("mcp_write") {
        bail!("This API key may not make changes (scope mcp_write).");
    }
    Ok(())
}

async fn run(s: &AppState, tool: &Tool, args: &Value) -> anyhow::Result<Value> {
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
                &password_keys(s),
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
            // Read-merge-write: serialized so two concurrent patches cannot drop each other's fields.
            static UPDATES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
            let _guard = UPDATES.lock().await;
            let old = monitors::get_one(&s.db, id).await.map_err(err)?;
            let mut base = serde_json::to_value(old)?;
            merge(
                &password_keys(s),
                &mut base,
                args.get("changes")
                    .ok_or_else(|| anyhow!("`changes` is required"))?,
            )?;
            // `active` in changes is ignored: monitors::save never writes it on update.
            let m: Monitor = serde_json::from_value(base)?;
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

/// Shallow merge of `changes` into `base`, `config` one level deeper. A [`MASK`] sent back for a value
/// that [`masked`] would hide keeps the stored value.
fn merge(secrets: &[String], base: &mut Value, changes: &Value) -> anyhow::Result<()> {
    let (Value::Object(base), Value::Object(changes)) = (base, changes) else {
        bail!("expected a JSON object");
    };
    let keep = |key: &str, old: Option<&Value>, new: &Value| {
        new == MASK && old.is_some_and(|o| sensitive(secrets, key, o))
    };
    for (k, v) in changes {
        match (k.as_str(), base.get_mut(k), v) {
            ("id" | "path_name" | "created_at", _, _) => {}
            ("config", Some(Value::Object(cfg)), Value::Object(new)) => {
                for (ck, cv) in new {
                    if !keep(ck, cfg.get(ck), cv) {
                        cfg.insert(ck.clone(), cv.clone());
                    }
                }
            }
            (_, old, _) if keep(k, old.as_deref(), v) => {}
            _ => {
                base.insert(k.clone(), v.clone());
            }
        }
    }
    Ok(())
}

/// Every config key any monitor type declares as a password: after a type change the old type's secret
/// can still sit in `config`.
fn password_keys(s: &AppState) -> Vec<String> {
    s.monitors
        .iter()
        .flat_map(|t| t.fields())
        .filter(|f| f.kind == FieldKind::Password)
        .map(|f| f.key)
        .collect()
}

const SECRET_WORDS: [&str; 9] = [
    "password",
    "passwd",
    "secret",
    "token",
    "privatekey",
    "private_key",
    "apikey",
    "api_key",
    "tlskey",
];

/// A non-empty string that is a password field, has a secret-like key, or carries credentials
/// (URL userinfo, `password=` / `token=` parameters, Authorization or API-key headers, PEM keys).
fn sensitive(secrets: &[String], key: &str, value: &Value) -> bool {
    let Some(v) = value.as_str().filter(|v| !v.is_empty()) else {
        return false;
    };
    let k = key.to_ascii_lowercase();
    let lower = v.to_ascii_lowercase();
    // A plain `…Url` key (e.g. an OAuth token URL) is judged by its value, not by "token" in the name;
    // with a query, fragment or userinfo it stays masked: encoded names and colon-less userinfo escape the value checks.
    let url_key = k.ends_with("url") && !v.contains(['?', '#', '@']);
    secrets.iter().any(|s| s == key)
        || (!url_key && SECRET_WORDS.iter().any(|w| k.contains(w)))
        || SECRET_WORDS
            .iter()
            .chain(&["pwd"])
            .any(|w| lower.contains(&format!("{w}=")))
        || ["authorization", "bearer ", "x-api-key", "-----begin"]
            .iter()
            .any(|w| lower.contains(w))
        || v.split_once("://").is_some_and(|(_, rest)| {
            rest.split(['/', '?', '#'])
                .next()
                .and_then(|authority| authority.rsplit_once('@'))
                .is_some_and(|(userinfo, _)| userinfo.contains(':'))
        })
}

/// The monitor as JSON with [`sensitive`] config values and a credential-bearing `url` replaced by [`MASK`].
/// `push_token` stays: it is part of the push URL users need.
fn masked(s: &AppState, m: Monitor) -> anyhow::Result<Value> {
    let secrets = password_keys(s);
    let mut v = serde_json::to_value(m)?;
    if let Some(url) = v.get_mut("url")
        && sensitive(&secrets, "url", url)
    {
        *url = json!(MASK);
    }
    if let Some(Value::Object(cfg)) = v.get_mut("config") {
        for (k, val) in cfg.iter_mut() {
            if sensitive(&secrets, k, val) {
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
        let secrets = ["basic_auth_pass".to_owned()];
        let mut base = json!({ "id": 7, "name": "a", "url": "https://u:p@h/x", "config": {
            "basic_auth_pass": "s3cret", "basic_auth_user": "u", "method": "GET" } });
        let changes = json!({ "id": 9, "path_name": "x", "name": "b", "url": MASK, "config": {
            "basic_auth_pass": MASK, "basic_auth_user": MASK, "method": "HEAD" } });
        merge(&secrets, &mut base, &changes).unwrap();
        assert_eq!(
            base,
            json!({ "id": 7, "name": "b", "url": "https://u:p@h/x", "config": {
                "basic_auth_pass": "s3cret", "basic_auth_user": MASK, "method": "HEAD" } }),
            "the mask only keeps values that would be masked"
        );
        assert!(merge(&secrets, &mut base, &json!([1])).is_err());
    }

    #[test]
    fn sensitive_values() {
        let secrets = ["basic_auth_pass".to_owned()];
        let yes = |k: &str, v: &str| sensitive(&secrets, k, &json!(v));
        assert!(yes("basic_auth_pass", "x"));
        assert!(yes("radiusSecret", "x") && yes("mqttPassword", "x") && yes("apiToken", "x"));
        assert!(yes(
            "databaseConnectionString",
            "postgres://user:pw@db:5432/app"
        ));
        assert!(yes(
            "databaseConnectionString",
            "Server=db;User Id=sa;Password=pw;"
        ));
        assert!(!yes("databaseConnectionString", "postgres://user@db/app"));
        assert!(yes("tlsKey", "x") && yes("url", "https://h/health?token=abc"));
        assert!(yes("headers", r#"{"Authorization": "Bearer abc"}"#));
        assert!(yes("headers", r#"{"X-API-Key": "abc"}"#));
        assert!(yes(
            "body",
            "-----BEGIN PRIVATE KEY-----
abc"
        ));
        assert!(!yes("headers", r#"{"Accept": "text/html"}"#));
        assert!(!yes("oauth_token_url", "https://idp.example/token"));
        assert!(!yes("oauthTokenUrl", "https://idp.example/token"));
        assert!(yes(
            "oauth_token_url",
            "https://idp.example/token?client_secret=x"
        ));
        assert!(yes(
            "oauth_token_url",
            "https://idp.example/token?sec%72et=x"
        ));
        assert!(!yes("url", "https://example.com/a@b:c"));
        assert!(!yes("basic_auth_user", "u") && !yes("basic_auth_pass", ""));
        assert!(!sensitive(&secrets, "basic_auth_pass", &json!(5)));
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
