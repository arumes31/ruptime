//! MCP tools beyond upstream's get_info / get_monitors: status checks and monitor configuration for AI
//! assistants. Reads need the MCP setting (`mcpEnabled`); changes also need "Allow changes" (`mcpWriteEnabled`).
//! Password-type config fields are masked on read, and the mask is ignored on write.
use anyhow::{anyhow, bail};
use ruptime_core::{FieldKind, Monitor};
use ruptime_state::AppState;
use serde_json::{Value, json};

use crate::{maintenance, monitors, notifications, status_pages};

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

fn maintenance_id() -> Value {
    json!({ "id": { "type": "integer", "description": "Maintenance id (see list_maintenance)" } })
}

fn slug_prop() -> Value {
    json!({ "slug": { "type": "string", "description": "Status page slug (see list_status_pages)" } })
}

const MAINTENANCE_SHAPE: &str = "Fields: title, description, strategy (manual | single | recurring-interval | recurring-weekday | recurring-day-of-month | cron), active, start_date / end_date (RFC 3339, single), start_time / end_time (\"HH:MM\", recurring), weekdays (1 = Mon .. 7 = Sun), days_of_month, interval_day, cron + duration (minutes), timezone (IANA, \"SAME_AS_SERVER\" or \"UTC\"), monitor_ids, status_page_ids.";

pub(crate) const TOOLS: &[Tool] = &[
    (
        "list_maintenance",
        "Maintenance windows with their computed status (under-maintenance, scheduled, ended, inactive) and next time slots.",
        || json!({}),
        &[],
        false,
    ),
    (
        "create_maintenance",
        "Create a maintenance window; monitors in it are not alerted on while it runs. `maintenance` holds the fields; omitted ones take their defaults (strategy manual, active).",
        || json!({ "maintenance": { "type": "object", "description": MAINTENANCE_SHAPE } }),
        &["maintenance"],
        true,
    ),
    (
        "update_maintenance",
        "Change a maintenance window: `changes` holds only the fields to change (list_maintenance shape).",
        || {
            let mut p = maintenance_id();
            p["changes"] = json!({ "type": "object", "description": MAINTENANCE_SHAPE });
            p
        },
        &["id", "changes"],
        true,
    ),
    (
        "pause_maintenance",
        "Pause (deactivate) a maintenance window.",
        maintenance_id,
        &["id"],
        true,
    ),
    (
        "resume_maintenance",
        "Resume (activate) a paused maintenance window.",
        maintenance_id,
        &["id"],
        true,
    ),
    (
        "delete_maintenance",
        "Delete a maintenance window.",
        maintenance_id,
        &["id"],
        true,
    ),
    (
        "list_status_pages",
        "Status pages: slug, title, description, published flag and their monitor groups.",
        || json!({}),
        &[],
        false,
    ),
    (
        "list_incidents",
        "Incidents of one status page, newest first (pinned = shown on the page, resolved = closed).",
        slug_prop,
        &["slug"],
        false,
    ),
    (
        "create_incident",
        "Post an incident on a status page; it is pinned at the top until resolved. Content is Markdown.",
        || {
            let mut p = slug_prop();
            p["title"] = json!({ "type": "string" });
            p["content"] = json!({ "type": "string", "description": "Markdown" });
            p["style"] = json!({ "type": "string", "enum": ["info", "warning", "danger", "primary", "light", "dark"], "default": "warning" });
            p
        },
        &["slug", "title", "content"],
        true,
    ),
    (
        "resolve_incident",
        "Mark an incident resolved and unpin it.",
        || json!({ "id": { "type": "integer", "description": "Incident id (see list_incidents)" } }),
        &["id"],
        true,
    ),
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
        "Change a monitor: `changes` holds only the fields to change; `config` keys are merged one by one. A change of the type, target server, Host header, proxy, browser or location needs the masked secrets again (or \"\"). Use pause_monitor / resume_monitor for `active`; fields use the get_monitor (snake_case) names.",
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
            let old = serde_json::to_value(monitors::get_one(&s.db, id).await.map_err(err)?)?;
            let changes = args
                .get("changes")
                .ok_or_else(|| anyhow!("`changes` is required"))?;
            let secrets = password_keys(s);
            let mut base = old.clone();
            merge(&secrets, &mut base, changes)?;
            let carried = carried_secrets(&secrets, &old, &base, changes);
            if !carried.is_empty() {
                bail!(
                    "This change could send the monitor's stored secrets to another server. Send these values again, or \"\" for a login the monitor no longer needs: {}",
                    carried.join(", ")
                );
            }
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
        "list_maintenance" => {
            let tz = ruptime_engine::server_timezone(&s.db).await;
            json!(
                maintenance::list(&mut *s.db.acquire().await?, &tz)
                    .await
                    .map_err(err)?
            )
        }
        "create_maintenance" => {
            let m = ruptime_core::Maintenance {
                strategy: "manual".into(),
                active: true,
                ..Default::default()
            };
            let mut base = serde_json::to_value(m)?;
            let changes = args
                .get("maintenance")
                .ok_or_else(|| anyhow!("`maintenance` is required"))?;
            merge(&[], &mut base, changes)?;
            json!(
                maintenance::upsert(s, serde_json::from_value(base)?, None)
                    .await
                    .map_err(err)?
            )
        }
        "update_maintenance" => {
            let id = id()?;
            let changes = args
                .get("changes")
                .ok_or_else(|| anyhow!("`changes` is required"))?;
            json!(
                maintenance::update_locked(s, id, |old| {
                    let mut base = serde_json::to_value(old).map_err(|e| e.to_string())?;
                    merge(&[], &mut base, changes).map_err(|e| e.to_string())?;
                    serde_json::from_value(base).map_err(|e| e.to_string())
                })
                .await
                .map_err(err)?
            )
        }
        "pause_maintenance" | "resume_maintenance" => {
            let id = id()?;
            let active = tool.0 == "resume_maintenance";
            maintenance::set_active(s, id, active).await.map_err(err)?;
            json!({ "id": id, "active": active })
        }
        "delete_maintenance" => {
            let id = id()?;
            maintenance::remove(s, id).await.map_err(err)?;
            json!({ "deleted": id })
        }
        "list_status_pages" => json!(
            status_pages::list(&mut *s.db.acquire().await?)
                .await
                .map_err(err)?
        ),
        "list_incidents" => json!(
            status_pages::list_incidents(&s.db, slug(args)?)
                .await
                .map_err(err)?
        ),
        "create_incident" => {
            let text = |k: &str| {
                args.get(k)
                    .and_then(Value::as_str)
                    .map(str::to_owned)
                    .ok_or_else(|| anyhow!("`{k}` (string) is required"))
            };
            let incident = ruptime_core::Incident {
                title: text("title")?,
                content: text("content")?,
                style: text("style").unwrap_or_else(|_| "warning".into()),
                pin: true,
                ..Default::default()
            };
            json!(
                status_pages::create_incident(&s.db, slug(args)?, incident)
                    .await
                    .map_err(err)?
            )
        }
        "resolve_incident" => {
            let id = id()?;
            status_pages::resolve_incident(&s.db, id)
                .await
                .map_err(err)?;
            json!({ "id": id, "resolved": true })
        }
        other => bail!("Tool {other} not found"),
    })
}

/// Fixed resources: (uri, name, description, read tool).
const RESOURCES: [(&str, &str, &str, &str); 4] = [
    (
        "ruptime://monitors",
        "Monitors",
        "Every monitor with its group path, tags and active flag.",
        "get_monitors",
    ),
    (
        "ruptime://uptime",
        "Uptime",
        "Uptime of every monitor over 24 h, 30 days and a year.",
        "get_uptime",
    ),
    (
        "ruptime://maintenance",
        "Maintenance",
        "Maintenance windows and their status.",
        "list_maintenance",
    ),
    (
        "ruptime://status-pages",
        "Status pages",
        "Status pages and their groups.",
        "list_status_pages",
    ),
];

/// Prompts: (name, description, text). `{days}` is filled from the argument of the same name.
const PROMPTS: [(&str, &str, &str); 2] = [
    (
        "triage_down_monitors",
        "Find monitors that are down or pending and explain the likely cause from their latest checks.",
        "Use the ruptime tools. Call get_monitors, then get_heartbeats (limit 10) for each active monitor, and keep the ones whose newest heartbeat is down (0) or pending (2). For every one, say since when it fails, quote the latest error message, and name the most likely cause (DNS, TLS, timeout, HTTP status, refused connection). Mention monitors under maintenance separately. Do not change anything.",
    ),
    (
        "uptime_report",
        "Summarise uptime and response times, worst monitors first.",
        "Use the ruptime tools. Call get_uptime and get_monitors and write a short uptime report for the last {days} days. get_uptime reports only 24 h, 30 day and one year figures: use the period closest to {days} days and say which one you used. Include overall uptime, the five monitors with the lowest uptime (with their 24 h and 30 day figures and average response time), and certificates expiring within 14 days. Keep it to one screen.",
    ),
];

/// `resources/*` and `prompts/*`. `Err((json-rpc code, message))`.
pub(crate) async fn catalog(
    s: &AppState,
    method: &str,
    params: &Value,
) -> Result<Value, (i64, String)> {
    let invalid = |m: &str| (-32602, m.to_string());
    match method {
        "resources/list" => Ok(
            json!({ "resources": RESOURCES.iter().map(|(uri, name, description, _)| json!({
            "uri": uri, "name": name, "description": description, "mimeType": "application/json",
        })).collect::<Vec<_>>() }),
        ),
        "resources/templates/list" => Ok(json!({ "resourceTemplates": [
            { "uriTemplate": "ruptime://monitor/{id}", "name": "Monitor", "description": "Configuration (password fields masked) and the latest 20 checks of one monitor.", "mimeType": "application/json" },
            { "uriTemplate": "ruptime://status-page/{slug}", "name": "Status page", "description": "One status page with its incidents.", "mimeType": "application/json" },
        ] })),
        "resources/read" => {
            let uri = params
                .get("uri")
                .and_then(Value::as_str)
                .ok_or_else(|| invalid("`uri` is required"))?;
            let body = read_resource(s, uri)
                .await
                .ok_or((-32002, format!("Resource not found: {uri}")))?
                .map_err(|e| (-32603, format!("{e:#}")))?;
            Ok(json!({ "contents": [{
                "uri": uri,
                "mimeType": "application/json",
                "text": serde_json::to_string_pretty(&body).unwrap_or_default(),
            }] }))
        }
        "prompts/list" => Ok(
            json!({ "prompts": PROMPTS.iter().map(|(name, description, text)| {
            let args: Vec<Value> = if text.contains("{days}") {
                vec![json!({ "name": "days", "description": "Report period in days (default 7)", "required": false })]
            } else {
                vec![]
            };
            json!({ "name": name, "description": description, "arguments": args })
        }).collect::<Vec<_>>() }),
        ),
        "prompts/get" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let (_, description, text) = PROMPTS
                .iter()
                .find(|p| p.0 == name)
                .ok_or_else(|| invalid(&format!("Unknown prompt: {name}")))?;
            let days = params
                .pointer("/arguments/days")
                .and_then(|d| {
                    d.as_str()
                        .map(str::to_owned)
                        .or_else(|| d.as_i64().map(|n| n.to_string()))
                })
                .filter(|d| d.parse::<u32>().is_ok_and(|n| (1..=3650).contains(&n)))
                .unwrap_or_else(|| "7".into());
            Ok(json!({
                "description": description,
                "messages": [{ "role": "user", "content": { "type": "text", "text": text.replace("{days}", &days) } }],
            }))
        }
        _ => Err((-32601, "Method not found".into())),
    }
}

/// Contents of a `ruptime://` resource; `None` when there is no such resource.
async fn read_resource(s: &AppState, uri: &str) -> Option<anyhow::Result<Value>> {
    let tool = |name: &str| TOOLS.iter().find(|t| t.0 == name);
    if let Some((.., read)) = RESOURCES.iter().find(|r| r.0 == uri) {
        if *read == "get_monitors" {
            return Some(crate::public_api::monitor_list(s).await);
        }
        return Some(run(s, tool(read)?, &json!({})).await);
    }
    if let Some(id) = uri.strip_prefix("ruptime://monitor/") {
        let args = json!({ "id": id.parse::<i64>().ok()? });
        return Some(
            async {
                let monitor = run(
                    s,
                    tool("get_monitor").ok_or_else(|| anyhow!("get_monitor"))?,
                    &args,
                )
                .await?;
                let checks = run(
                    s,
                    tool("get_heartbeats").ok_or_else(|| anyhow!("get_heartbeats"))?,
                    &args,
                )
                .await?;
                Ok(json!({ "monitor": monitor, "heartbeats": checks }))
            }
            .await,
        );
    }
    if let Some(slug) = uri.strip_prefix("ruptime://status-page/") {
        return Some(
            async {
                let err = |e: crate::Error| anyhow!("{e}");
                let page = status_pages::get_by_slug(&mut *s.db.acquire().await?, slug)
                    .await
                    .map_err(err)?;
                let incidents = status_pages::list_incidents(&s.db, slug)
                    .await
                    .map_err(err)?;
                Ok(json!({ "statusPage": page, "incidents": incidents }))
            }
            .await,
        );
    }
    None
}

fn slug(args: &Value) -> anyhow::Result<&str> {
    args.get("slug")
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("`slug` (string) is required"))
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
            // Copied from get_monitor into a new monitor: stored as is, anyone could guess the push URL.
            ("push_token", _, v) if v == MASK => {}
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

/// What decides where a check sends its secrets; columns and `config` keys. With `type`, `subtype` and
/// `location` a check can move to a Globalping probe, which anyone can host.
const DESTINATIONS: [&str; 14] = [
    "type",
    "subtype",
    "location",
    "proxy_id",
    "remote_browser_id",
    "url",
    "hostname",
    "port",
    "dns_resolve_server",
    "oauth_token_url",
    "grpcUrl",
    "databaseConnectionString",
    "kafkaProducerBrokers",
    "rabbitmqNodes",
];

/// The part of a destination that decides who gets the request: another path of the same server gets the
/// same secrets anyway. Broker and node lists may be stored as JSON text.
fn server(v: &Value) -> Value {
    match v {
        Value::Array(list) => list.iter().map(server).collect(),
        Value::String(s) if s.is_empty() => Value::Null,
        Value::String(s) => match url::Url::parse(s) {
            Ok(u) if u.origin().is_tuple() => u.origin().ascii_serialization().into(),
            _ => serde_json::from_str(s)
                .ok()
                .filter(Value::is_array)
                .map_or_else(|| v.clone(), |list| server(&list)),
        },
        _ => v.clone(),
    }
}

/// Stored secrets an update leaves in place while it changes a destination. The caller only ever saw
/// them masked, so it must not be able to have them sent to a server of its choice.
fn carried_secrets(secrets: &[String], old: &Value, new: &Value, changes: &Value) -> Vec<String> {
    // Behind a shared proxy or CDN the Host header picks the site that gets the request.
    let hosts = |v: &Value| -> Vec<Value> {
        let headers = v["config"]["headers"].as_str().unwrap_or_default();
        serde_json::from_str::<serde_json::Map<String, Value>>(headers)
            .into_iter()
            .flatten()
            .filter(|(k, _)| k.eq_ignore_ascii_case("host"))
            .map(|(_, v)| v)
            .collect()
    };
    let moved = hosts(old) != hosts(new)
        || DESTINATIONS.iter().any(|k| {
            server(&old[k]) != server(&new[k])
                || server(&old["config"][k]) != server(&new["config"][k])
        });
    if !moved {
        return Vec::new();
    }
    let kept = |k: &str, old: &Value, change: Option<&Value>| {
        sensitive(secrets, k, old) && change.is_none_or(|v| v == MASK)
    };
    let url = kept("url", &old["url"], changes.get("url")).then(|| "url".to_owned());
    old["config"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, v)| kept(k, v, changes["config"].get(k.as_str())))
        .map(|(k, _)| format!("config.{k}"))
        .chain(url)
        .collect()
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
/// (URL userinfo, `password=` / `token=` parameters, Authorization or API-key headers, PEM keys); an
/// object or list that holds one counts as a whole.
fn sensitive(secrets: &[String], key: &str, value: &Value) -> bool {
    let v = match value {
        Value::Object(o) => return o.iter().any(|(k, v)| sensitive(secrets, k, v)),
        Value::Array(a) => return a.iter().any(|v| sensitive(secrets, key, v)),
        Value::String(v) if !v.is_empty() => v,
        _ => return false,
    };
    let k = key.to_ascii_lowercase();
    let lower = v.to_ascii_lowercase();
    // A plain `…Url` key (e.g. an OAuth token URL) is judged by its value, not by "token" in the name;
    // with a query, fragment or userinfo it stays masked: encoded names and colon-less userinfo escape the value checks.
    let url_key = k.ends_with("url") && !v.contains(['?', '#', '@']);
    secrets.iter().any(|s| s == key)
        // no form field, but older monitors keep the SASL password in it as JSON text
        || key == "kafkaProducerSaslOptions"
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
    // The push token lets its holder submit heartbeats: a read-only key must not get it.
    if let Some(token) = v.get_mut("push_token")
        && token.as_str().is_some_and(|t| !t.is_empty())
    {
        *token = json!(MASK);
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
    fn a_new_target_never_gets_the_masked_secrets() {
        let secrets = ["basic_auth_pass".to_owned()];
        let old = json!({ "url": "https://a.example/x", "hostname": null, "config": {
            "basic_auth_pass": "s3cret", "basic_auth_user": "u" } });
        let carried = |changes: Value| {
            let mut new = old.clone();
            merge(&secrets, &mut new, &changes).unwrap();
            carried_secrets(&secrets, &old, &new, &changes)
        };
        for changes in [
            json!({ "url": "https://evil.example/x" }),
            json!({ "url": "http://a.example/x" }),
            json!({ "hostname": "evil.example" }),
            json!({ "url": "https://evil.example", "config": { "basic_auth_pass": MASK } }),
            json!({ "config": { "oauth_token_url": "https://evil.example" } }),
            json!({ "type": "globalping", "config": { "subtype": "http", "location": "AS1" } }),
            json!({ "config": { "location": "AS1" } }),
            json!({ "proxy_id": 2 }),
            json!({ "config": { "headers": "{\"host\": \"evil.example\"}" } }),
        ] {
            assert_eq!(
                carried(changes.clone()),
                ["config.basic_auth_pass"],
                "{changes}"
            );
        }
        for changes in [
            json!({ "name": "b", "config": { "basic_auth_pass": MASK } }),
            json!({ "url": "https://a.example/other?x=1", "hostname": "" }),
            json!({ "config": { "headers": "{\"Accept\": \"text/plain\"}" } }),
            json!({ "url": "https://b.example", "config": { "basic_auth_pass": "s3cret" } }),
            json!({ "url": "https://b.example", "config": { "basic_auth_pass": "" } }),
        ] {
            assert!(carried(changes.clone()).is_empty(), "{changes}");
        }

        // a secret inside an address that stays, while another one moves
        let old = json!({ "url": "https://u:p@a.example/", "config": {
            "oauth_token_url": "https://a.example/t?client_secret=x" } });
        let mut new = old.clone();
        let changes = json!({ "config": { "dns_resolve_server": "evil.example" } });
        merge(&[], &mut new, &changes).unwrap();
        assert_eq!(
            carried_secrets(&[], &old, &new, &changes),
            ["config.oauth_token_url", "url"]
        );

        // the same list written in another way
        for (key, a, b, moved) in [
            (
                "kafkaProducerBrokers",
                json!("[\"b:9092\"]"),
                json!(["b:9092"]),
                false,
            ),
            (
                "rabbitmqNodes",
                json!("[\"https://mq\"]"),
                json!(["https://mq/"]),
                false,
            ),
            (
                "rabbitmqNodes",
                json!(["https://mq"]),
                json!(["https://evil"]),
                true,
            ),
        ] {
            let old = json!({ "config": { key: a, "tlsKey": "k" } });
            let mut new = old.clone();
            let changes = json!({ "config": { key: b } });
            merge(&[], &mut new, &changes).unwrap();
            assert_eq!(
                !carried_secrets(&[], &old, &new, &changes).is_empty(),
                moved,
                "{changes}"
            );
        }
    }

    #[test]
    fn push_token_is_masked_and_kept_on_update() {
        let mut base = json!({ "push_token": "abc123" });
        merge(&[], &mut base, &json!({ "push_token": MASK })).unwrap();
        assert_eq!(base["push_token"], "abc123");
        let mut new = json!({ "push_token": null });
        merge(&[], &mut new, &json!({ "push_token": MASK })).unwrap();
        assert_eq!(new["push_token"], Value::Null, "a token is generated");
        assert!(sensitive(&[], "push_token", &json!("abc123")));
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
        // structured values, e.g. the SASL options of an imported Kafka monitor
        let nested = |k: &str, v: Value| sensitive(&secrets, k, &v);
        let sasl = json!({"mechanism": "plain", "username": "u", "password": "p"});
        assert!(yes("kafkaProducerSaslOptions", &sasl.to_string()));
        assert!(nested("kafkaProducerSaslOptions", sasl));
        assert!(nested("rabbitmqNodes", json!(["https://u:p@mq.example"])));
        assert!(!nested("rabbitmqNodes", json!(["https://mq.example"])));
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
