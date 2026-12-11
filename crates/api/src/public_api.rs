//! Public REST API and MCP endpoint, authenticated with an API key (upstream server/routers/api-router.js
//! openAPIRouter, server/auth.ts requireApiKey, server/routers/mcp-router.ts).
use std::collections::{HashMap, HashSet};

use axum::extract::State;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, Method, StatusCode, header};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{any, get};
use axum::{Json, Router};
use chrono::Utc;
use ruptime_state::AppState;
use serde_json::{Value, json};

use crate::Auth;
use crate::system::{origin_allowed, server_info};

pub(crate) fn routes<A: Auth>() -> Router<AppState> {
    Router::new()
        .route("/api/info", get(info_h))
        .route("/api/openapi.json", get(openapi_h::<A>))
        .route("/api/docs", get(docs_h::<A>))
        .route("/mcp", any(mcp_h))
}

/// `{ok: false, msg}` with a status, upstream's API error body.
fn fail(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({ "ok": false, "msg": msg }))).into_response()
}

fn internal(msg: &str, e: impl std::fmt::Display) -> Response {
    tracing::error!(target: "api", "{msg}: {e}");
    fail(StatusCode::INTERNAL_SERVER_ERROR, msg)
}

/// An API call rather than a dashboard one: an Authorization header and no session cookie.
pub(crate) fn is_api_request(headers: &HeaderMap) -> bool {
    headers.contains_key(header::AUTHORIZATION) && !ruptime_auth::has_session_cookie(headers)
}

/// Upstream readApiKey: the last word of the Authorization header.
fn read_api_key(headers: &HeaderMap) -> Option<&str> {
    let v = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    v.trim().split(' ').next_back().filter(|k| !k.is_empty())
}

/// The REST API is off unless switched on; the MCP server is on unless switched off. A non-boolean value counts as unset.
async fn setting_on(s: &AppState, key: &str, default: bool) -> Result<bool, Box<Response>> {
    ruptime_state::get_setting(&s.db, key)
        .await
        .map(|v| v.and_then(|v| v.as_bool()).unwrap_or(default))
        .map_err(|e| Box::new(internal("Internal server error", e)))
}

async fn api_enabled(s: &AppState) -> Result<bool, Box<Response>> {
    setting_on(s, "apiEnabled", false).await
}

/// Upstream requireApiKey: API enabled, then [`check_api_key`].
pub(crate) async fn require_api_key(s: &AppState, parts: &mut Parts) -> Result<i64, Box<Response>> {
    if !api_enabled(s).await? {
        return Err(Box::new(fail(StatusCode::FORBIDDEN, "The API is disabled")));
    }
    check_api_key(s, parts, "rest_read")
        .await
        .map(|k| k.user_id)
}

/// Rate limit (rejected requests count too), then a valid API key. Never accepts a session cookie.
/// A per-IP bucket comes first, so one client sending junk keys cannot drain the shared one.
async fn check_api_key(
    s: &AppState,
    parts: &mut Parts,
    scope: &str,
) -> Result<ruptime_auth::KeyAuth, Box<Response>> {
    let ip = ruptime_auth::client_ip(s, parts).await;
    if !ruptime_auth::api_ip_pass(&ip) || !ruptime_auth::api_pass() {
        return Err(Box::new(fail(
            StatusCode::TOO_MANY_REQUESTS,
            ruptime_auth::RATE_LIMIT_MESSAGE,
        )));
    }
    let Some(key) = read_api_key(&parts.headers) else {
        ruptime_auth::api_key_failed(&ip);
        return Err(Box::new(fail(StatusCode::UNAUTHORIZED, "Missing API key")));
    };
    let Some(auth) = ruptime_auth::verify_key(&s.db, key).await else {
        ruptime_auth::api_key_failed(&ip);
        return Err(Box::new(fail(StatusCode::UNAUTHORIZED, "Invalid API key")));
    };
    if !auth.can(scope) {
        let msg = if scope == "rest_read" {
            "This API key may not use the REST API (scope rest_read)"
        } else {
            "This API key may not use MCP (scope mcp_read)"
        };
        return Err(Box::new(fail(StatusCode::FORBIDDEN, msg)));
    }
    Ok(auth)
}

/// Upstream hasApiAccess: a dashboard session or a valid API key.
async fn has_api_access<A: Auth>(s: &AppState, parts: &mut Parts) -> bool {
    if A::from_request_parts(parts, s).await.is_ok() {
        return true;
    }
    match read_api_key(&parts.headers) {
        Some(key) => ruptime_auth::verify_api_key(&s.db, key).await.is_some(),
        None => false,
    }
}

// ---------- payloads (shared by REST and MCP) ----------

/// Upstream getInfo().
async fn info(s: &AppState) -> anyhow::Result<Value> {
    let i = server_info(s).await.map_err(|e| anyhow::anyhow!("{e}"))?;
    let offset = i
        .server_timezone
        .parse::<chrono_tz::Tz>()
        .map(|tz| Utc::now().with_timezone(&tz).format("%:z").to_string())
        .unwrap_or_else(|_| "+00:00".into());
    Ok(json!({
        "primaryBaseURL": i.primary_base_url,
        "serverTimezone": i.server_timezone,
        "serverTimezoneOffset": offset,
        "version": i.version,
        "latestVersion": i.latest_version,
        "isContainer": i.is_container,
        "dbType": "postgres",
        "runtime": { "platform": node_platform(), "arch": node_arch() },
    }))
}

/// Node's process.platform names.
fn node_platform() -> &'static str {
    match std::env::consts::OS {
        "windows" => "win32",
        "macos" => "darwin",
        os => os,
    }
}

/// Node's process.arch names.
fn node_arch() -> &'static str {
    match std::env::consts::ARCH {
        "x86_64" => "x64",
        "x86" => "ia32",
        "aarch64" => "arm64",
        "powerpc64" => "ppc64",
        arch => arch,
    }
}

#[derive(sqlx::FromRow)]
struct Row {
    id: i64,
    name: String,
    #[sqlx(rename = "type")]
    kind: String,
    active: bool,
    parent_id: Option<i64>,
    interval: i32,
    weight: i32,
}

/// Upstream getMonitorJSONList(null, true): every monitor as toCompactMonitor, `weight DESC, name` order.
async fn compact_monitors(s: &AppState) -> anyhow::Result<Vec<Value>> {
    let rows = sqlx::query_as::<_, Row>(
        "SELECT id, name, type, active, parent_id, interval, weight FROM monitors ORDER BY weight DESC, name",
    )
    .fetch_all(&s.db)
    .await?;
    let tags = sqlx::query_as::<_, (i64, i64, String, String, String)>(
        "SELECT mt.monitor_id, mt.tag_id, mt.value, t.name, t.color FROM monitor_tags mt \
         JOIN tags t ON t.id = mt.tag_id ORDER BY mt.id",
    )
    .fetch_all(&s.db)
    .await?;
    let mut tag_map: HashMap<i64, Vec<Value>> = HashMap::new();
    for (monitor_id, tag_id, value, name, color) in tags {
        tag_map.entry(monitor_id).or_default().push(json!({
            "tag_id": tag_id, "monitor_id": monitor_id, "value": value, "name": name, "color": color,
        }));
    }
    let tree = Tree::new(&rows);
    Ok(rows
        .iter()
        .map(|m| {
            let path = tree.path(m.id);
            json!({
                "id": m.id,
                "name": m.name,
                "type": m.kind,
                "active": m.active && tree.parent_active(m.id),
                "parent": m.parent_id,
                "childrenIDs": tree.descendants(m.id),
                "tags": tag_map.remove(&m.id).unwrap_or_default(),
                "pathName": path.join(" / "),
                "path": path,
                "interval": m.interval,
                "weight": m.weight,
            })
        })
        .collect())
}

/// Monitor group tree walks (upstream Monitor.preparePreloadData). Each walk stops at a cycle.
struct Tree<'a> {
    by_id: HashMap<i64, &'a Row>,
    children: HashMap<i64, Vec<i64>>,
}

impl<'a> Tree<'a> {
    fn new(rows: &'a [Row]) -> Self {
        let by_id: HashMap<i64, &Row> = rows.iter().map(|r| (r.id, r)).collect();
        let mut sorted: Vec<&Row> = rows.iter().collect();
        sorted.sort_by_key(|r| r.id);
        let mut children: HashMap<i64, Vec<i64>> = HashMap::new();
        for r in sorted {
            if let Some(p) = r.parent_id {
                children.entry(p).or_default().push(r.id);
            }
        }
        Tree { by_id, children }
    }

    /// Ancestors from the parent upwards.
    fn ancestors(&self, id: i64) -> Vec<&'a Row> {
        let mut seen = HashSet::from([id]);
        let mut out = Vec::new();
        let mut cur = self.by_id.get(&id).and_then(|r| r.parent_id);
        while let Some(p) = cur
            && seen.insert(p)
            && let Some(row) = self.by_id.get(&p)
        {
            out.push(*row);
            cur = row.parent_id;
        }
        out
    }

    fn parent_active(&self, id: i64) -> bool {
        self.ancestors(id).iter().all(|r| r.active)
    }

    fn path(&self, id: i64) -> Vec<String> {
        let Some(me) = self.by_id.get(&id) else {
            return Vec::new();
        };
        let mut path: Vec<String> = self
            .ancestors(id)
            .iter()
            .rev()
            .map(|r| r.name.clone())
            .collect();
        path.push(me.name.clone());
        path
    }

    /// All descendants, depth first (upstream allChildrenIDs).
    fn descendants(&self, id: i64) -> Vec<i64> {
        fn walk(t: &Tree, id: i64, seen: &mut HashSet<i64>, out: &mut Vec<i64>) {
            for &c in t.children.get(&id).into_iter().flatten() {
                if seen.insert(c) {
                    out.push(c);
                    walk(t, c, seen, out);
                }
            }
        }
        let mut out = Vec::new();
        walk(self, id, &mut HashSet::from([id]), &mut out);
        out
    }
}

/// The documented operations (upstream apiOperations): (operationId, path, summary, description, error).
const OPERATIONS: [(&str, &str, &str, &str, &str); 2] = [
    (
        "get_info",
        "/api/info",
        "Get the server information",
        "The same payload the dashboard receives from the `info` socket event.",
        "Failed to get the server information",
    ),
    (
        "get_monitors",
        "/api/monitors",
        "Get all monitors",
        "The compact monitor list the dashboard receives after logging in, without secrets.",
        "Failed to get the monitors",
    ),
];

/// Narrows a monitor list (`get_monitors`, `/api/uptime`): query string on REST, tool arguments on MCP.
#[derive(Debug, Default, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Filter {
    limit: Option<usize>,
    offset: Option<usize>,
    /// Tag name, case-insensitive.
    tag: Option<String>,
    #[serde(rename = "type")]
    kind: Option<String>,
    /// Last heartbeat status (only `/api/uptime` entries carry one).
    status: Option<i64>,
    active: Option<bool>,
}

impl Filter {
    fn from_query(uri: &axum::http::Uri) -> Result<Self, Box<Response>> {
        axum::extract::Query::<Self>::try_from_uri(uri)
            .map(|q| q.0)
            .map_err(|_| Box::new(fail(StatusCode::BAD_REQUEST, "Invalid query parameters")))
    }

    /// `(page, total matching)`, in list order.
    fn apply(&self, list: Vec<Value>) -> (Vec<Value>, usize) {
        let tag = self.tag.as_deref().map(str::to_lowercase);
        let matching: Vec<Value> = list
            .into_iter()
            .filter(|m| self.kind.as_deref().is_none_or(|k| m["type"] == k))
            .filter(|m| self.active.is_none_or(|a| m["active"] == a))
            .filter(|m| self.status.is_none_or(|st| m["status"] == st))
            .filter(|m| {
                tag.as_deref().is_none_or(|t| {
                    m["tags"].as_array().is_some_and(|tags| {
                        tags.iter()
                            .any(|x| x["name"].as_str().is_some_and(|n| n.to_lowercase() == t))
                    })
                })
            })
            .collect();
        let total = matching.len();
        let page = matching
            .into_iter()
            .skip(self.offset.unwrap_or(0))
            .take(self.limit.unwrap_or(usize::MAX))
            .collect();
        (page, total)
    }
}

/// JSON Schema of [`Filter`] (MCP inputs).
fn filter_schema(with_status: bool) -> Value {
    let mut p = json!({
        "limit": { "type": "integer", "minimum": 1 },
        "offset": { "type": "integer", "minimum": 0 },
        "tag": { "type": "string", "description": "Only monitors with this tag name" },
        "type": { "type": "string", "description": "Only this monitor type, e.g. http" },
        "active": { "type": "boolean" },
    });
    if with_status {
        p["status"] = json!({ "type": "integer", "description": "Last status: 0 down, 1 up, 2 pending, 3 maintenance" });
    }
    p
}

/// The compact monitor list (MCP resource `ruptime://monitors`).
pub(crate) async fn monitor_list(s: &AppState) -> anyhow::Result<Value> {
    compact_monitors(s).await.map(Value::from)
}

/// Runs an operation: `{info}` or `{monitors, total}` (without the `ok` flag). `None` for an unknown id.
async fn resolve(
    s: &AppState,
    operation_id: &str,
    filter: &Filter,
) -> Option<anyhow::Result<Value>> {
    Some(match operation_id {
        "get_info" => info(s).await.map(|i| json!({ "info": i })),
        "get_monitors" => compact_monitors(s).await.map(|m| {
            let (monitors, total) = filter.apply(m);
            json!({ "monitors": monitors, "total": total })
        }),
        _ => return None,
    })
}

/// Upstream createRouteHandler: `{ok: true, ...body}` or 500 `{ok: false, msg}`.
async fn answer(s: &AppState, operation_id: &str, filter: &Filter) -> Response {
    let error = OPERATIONS
        .iter()
        .find(|o| o.0 == operation_id)
        .map_or("Internal server error", |o| o.4);
    match resolve(s, operation_id, filter).await {
        Some(Ok(Value::Object(mut body))) => {
            body.insert("ok".into(), Value::Bool(true));
            Json(Value::Object(body)).into_response()
        }
        Some(Ok(_)) | None => fail(StatusCode::INTERNAL_SERVER_ERROR, error),
        Some(Err(e)) => internal(error, format!("Failed to run {operation_id}: {e:#}")),
    }
}

async fn info_h(State(s): State<AppState>, mut parts: Parts) -> Response {
    if let Err(r) = require_api_key(&s, &mut parts).await {
        return *r;
    }
    answer(&s, "get_info", &Filter::default()).await
}

/// GET /api/monitors with an API key (called from the monitors list handler).
pub(crate) async fn monitors(s: &AppState, parts: &mut Parts) -> Response {
    if let Err(r) = require_api_key(s, parts).await {
        return *r;
    }
    match Filter::from_query(&parts.uri) {
        Ok(f) => answer(s, "get_monitors", &f).await,
        Err(r) => *r,
    }
}

/// GET /api/uptime with an API key: every monitor with its last status and uptime, for dashboards such as rdash.
/// `status` is the last heartbeat's (0 down, 1 up, 2 pending, 3 maintenance), `null` before the first check.
pub(crate) async fn uptime(s: &AppState, parts: &mut Parts) -> Response {
    if let Err(r) = require_api_key(s, parts).await {
        return *r;
    }
    let filter = match Filter::from_query(&parts.uri) {
        Ok(f) => f,
        Err(r) => return *r,
    };
    match uptime_status(s).await {
        Ok(list) => {
            let (list, total) = filter.apply(list);
            Json(json!({ "ok": true, "uptime": list, "total": total })).into_response()
        }
        Err(e) => internal("Failed to get the uptime", format!("{e:#}")),
    }
}
/// Monitor id, newest beat (status, time, ping), type, the url and hostname columns, and the config's subtype, url
/// and hostname (globalping keeps its target there).
type LastRow = (
    i64,
    Option<i16>,
    Option<chrono::DateTime<Utc>>,
    Option<f64>,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
);

async fn uptime_status(s: &AppState) -> anyhow::Result<Vec<Value>> {
    let monitors = compact_monitors(s).await?;
    let ids: Vec<i64> = monitors.iter().filter_map(|m| m["id"].as_i64()).collect();
    let mut summaries: HashMap<i64, ruptime_core::UptimeSummary> =
        ruptime_engine::uptime::summary_many(&s.db, &ids)
            .await?
            .into_iter()
            .map(|x| (x.uptime.monitor_id, x.uptime))
            .collect();
    type Last = (
        Option<i16>,
        Option<chrono::DateTime<Utc>>,
        Option<f64>,
        Option<String>,
    );
    let mut last: HashMap<i64, Last> = sqlx::query_as::<
        _,
        LastRow,
    >(
        "SELECT m.id, h.status, h.time, h.ping, m.type, m.url, m.hostname, m.config->>'subtype', m.config->>'url', \
         m.config->>'hostname' FROM monitors m LEFT JOIN LATERAL \
         (SELECT status, time, ping FROM heartbeats WHERE monitor_id = m.id ORDER BY time DESC, id DESC LIMIT 1) h ON TRUE",
    )
    .fetch_all(&s.db)
    .await?
    .into_iter()
    .map(|(id, st, t, ping, kind, url, hostname, sub, c_url, c_host)| {
        (id, (st, t, ping, monitor_host(&kind, sub.as_deref(), [c_url, url], [c_host, hostname])))
    })
    .collect();
    Ok(monitors
        .into_iter()
        .map(|m| {
            let id = m["id"].as_i64().unwrap_or_default();
            let u = summaries.remove(&id).unwrap_or_default();
            let (status, time, ping, host) = last.remove(&id).unwrap_or_default();
            json!({
                "id": id,
                "name": m["name"],
                "type": m["type"],
                "active": m["active"],
                "pathName": m["pathName"],
                "tags": m["tags"],
                "host": host,
                "status": status,
                "lastCheck": time,
                "ping": ping,
                "uptime24h": u.uptime_24h,
                "uptime30d": u.uptime_30d,
                "avgPing24h": u.avg_ping_24h,
                "certExpiryDays": u.cert_expiry_days,
            })
        })
        .collect())
}

/// The host a monitor checks, without credentials, path or query, so dashboards can match monitors to their
/// apps: the URL's host for URL-based types, else the hostname field (a `scheme://` prefix such as MQTT's is
/// dropped). Each falls back to the other when empty.
fn host_of(kind: &str, url: Option<&str>, hostname: Option<&str>) -> Option<String> {
    fn bare(h: &str) -> Option<String> {
        let h = h.trim();
        if h.contains("://") {
            return url::Url::parse(h).ok()?.host_str().map(str::to_owned);
        }
        Some(h.to_owned()).filter(|h| !h.is_empty())
    }
    let from_url = || url.and_then(|u| url::Url::parse(u).ok()?.host_str().map(str::to_owned));
    let from_hostname = || hostname.and_then(bare);
    let url_first = matches!(
        kind,
        "http" | "keyword" | "json-query" | "websocket-upgrade" | "real-browser" | "globalping"
    );
    let host = if url_first {
        from_url().or_else(from_hostname)
    } else {
        from_hostname().or_else(from_url)
    };
    host.filter(|h| !h.is_empty())
}

/// The host a monitor checks. Globalping keeps its target in its config (`url` for the http subtype, `hostname`
/// for ping and dns) and falls back to the columns of monitors saved before; other types use the columns.
/// `urls` and `hosts` hold the config value first, then the column.
fn monitor_host(
    kind: &str,
    subtype: Option<&str>,
    urls: [Option<String>; 2],
    hosts: [Option<String>; 2],
) -> Option<String> {
    let first = |v: [Option<String>; 2]| v.into_iter().flatten().find(|x| !x.trim().is_empty());
    if kind == "globalping" {
        let kind = if subtype == Some("http") {
            "http"
        } else {
            "ping"
        };
        return host_of(kind, first(urls).as_deref(), first(hosts).as_deref());
    }
    let [_, url] = urls;
    let [_, host] = hosts;
    host_of(kind, url.as_deref(), host.as_deref())
}

// ---------- OpenAPI document and docs page ----------

/// OpenAPI query parameters of [`Filter`].
fn query_params(with_status: bool) -> Value {
    let Value::Object(props) = filter_schema(with_status) else {
        return json!([]);
    };
    json!(
        props
            .into_iter()
            .map(|(name, schema)| json!({ "name": name, "in": "query", "required": false, "schema": schema }))
            .collect::<Vec<_>>()
    )
}

fn openapi_document() -> Value {
    let error_responses = json!({
        "401": { "description": "Missing or invalid API key", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Error" } } } },
        "403": { "description": "The API is disabled", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Error" } } } },
        "429": { "description": "Rate limit exceeded", "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Error" } } } },
    });
    let ok = |description: &str, key: &str, schema: Value| {
        let mut properties = serde_json::Map::new();
        properties.insert("ok".into(), json!({ "type": "boolean", "const": true }));
        properties.insert(key.into(), schema);
        json!({
            "description": description,
            "content": { "application/json": { "schema": {
                "type": "object",
                "properties": properties,
                "required": ["ok", key],
            } } },
        })
    };
    // List responses also carry `total`, the match count before limit/offset.
    let with_total = |mut r: Value| {
        let schema = &mut r["content"]["application/json"]["schema"];
        schema["properties"]["total"] = json!({ "type": "integer", "minimum": 0 });
        if let Some(req) = schema["required"].as_array_mut() {
            req.push("total".into());
        }
        r
    };
    let mut paths = serde_json::Map::new();
    for (id, path, summary, description, _) in OPERATIONS {
        let success = match id {
            "get_info" => ok(
                "Server information",
                "info",
                json!({ "$ref": "#/components/schemas/Info" }),
            ),
            _ => with_total(ok(
                "Monitor list",
                "monitors",
                json!({ "type": "array", "items": { "$ref": "#/components/schemas/Monitor" } }),
            )),
        };
        let mut responses = error_responses.clone();
        responses["200"] = success;
        paths.insert(
            path.into(),
            json!({ "get": {
                "security": [{ "bearerAuth": [] }],
                "operationId": id,
                "summary": summary,
                "description": description,
                "parameters": if id == "get_monitors" { query_params(false) } else { json!([]) },
                "responses": responses,
            } }),
        );
    }
    let mut responses = error_responses.clone();
    responses["200"] = with_total(ok(
        "Monitor status and uptime",
        "uptime",
        json!({ "type": "array", "items": { "$ref": "#/components/schemas/MonitorUptime" } }),
    ));
    paths.insert(
        "/api/uptime".into(),
        json!({ "get": {
            "security": [{ "bearerAuth": [] }],
            "operationId": "get_uptime_status",
            "summary": "Get the status and uptime of all monitors",
            "description": "Every monitor with the host it checks (no credentials, path or query), its last heartbeat (status 0 down, 1 up, 2 pending, 3 maintenance, null before the first check) and its uptime ratios (0 to 1). `total` counts the matches before limit/offset.",
            "parameters": query_params(true),
            "responses": responses,
        } }),
    );
    let s = |t: &str| json!({ "type": t });
    let nullable = |t: &str| json!({ "type": [t, "null"] });
    json!({
        "openapi": "3.1.0",
        "info": {
            "title": "ruptime API",
            "version": env!("CARGO_PKG_VERSION"),
            "description": "Alpha. Requires an API key and the `API and MCP` setting to be enabled.",
        },
        "components": {
            "securitySchemes": { "bearerAuth": { "type": "http", "scheme": "bearer" } },
            "schemas": {
                "Error": {
                    "type": "object",
                    "properties": { "ok": { "type": "boolean", "const": false }, "msg": s("string") },
                    "required": ["ok", "msg"],
                },
                "Info": {
                    "type": "object",
                    "properties": {
                        "primaryBaseURL": nullable("string"),
                        "serverTimezone": s("string"),
                        "serverTimezoneOffset": s("string"),
                        "version": s("string"),
                        "latestVersion": nullable("string"),
                        "isContainer": s("boolean"),
                        "dbType": s("string"),
                        "runtime": {
                            "type": "object",
                            "properties": { "platform": s("string"), "arch": s("string") },
                            "required": ["platform", "arch"],
                        },
                    },
                    "required": ["primaryBaseURL", "serverTimezone", "serverTimezoneOffset", "version",
                                 "latestVersion", "isContainer", "dbType", "runtime"],
                },
                "Tag": {
                    "type": "object",
                    "properties": {
                        "tag_id": s("number"),
                        "monitor_id": s("number"),
                        "value": nullable("string"),
                        "name": s("string"),
                        "color": s("string"),
                    },
                    "required": ["tag_id", "monitor_id", "value", "name", "color"],
                },
                "Monitor": {
                    "type": "object",
                    "properties": {
                        "id": s("number"),
                        "name": s("string"),
                        "type": s("string"),
                        "active": s("boolean"),
                        "parent": nullable("number"),
                        "childrenIDs": { "type": "array", "items": s("number") },
                        "tags": { "type": "array", "items": { "$ref": "#/components/schemas/Tag" } },
                        "path": { "type": "array", "items": s("string") },
                        "pathName": s("string"),
                        "interval": s("number"),
                        "weight": nullable("number"),
                    },
                    "required": ["id", "name", "type", "active", "parent", "childrenIDs", "tags", "path",
                                 "pathName", "interval", "weight"],
                },
                "MonitorUptime": {
                    "type": "object",
                    "properties": {
                        "id": s("number"),
                        "name": s("string"),
                        "type": s("string"),
                        "active": s("boolean"),
                        "pathName": s("string"),
                        "tags": { "type": "array", "items": { "$ref": "#/components/schemas/Tag" } },
                        "host": nullable("string"),
                        "status": { "type": ["number", "null"], "enum": [0, 1, 2, 3, null] },
                        "lastCheck": { "type": ["string", "null"], "format": "date-time" },
                        "ping": nullable("number"),
                        "uptime24h": s("number"),
                        "uptime30d": s("number"),
                        "avgPing24h": nullable("number"),
                        "certExpiryDays": nullable("number"),
                    },
                    "required": ["id", "name", "type", "active", "pathName", "tags", "host", "status", "lastCheck", "ping",
                                 "uptime24h", "uptime30d", "avgPing24h", "certExpiryDays"],
                },
            },
        },
        "paths": paths,
    })
}

/// Upstream requireApiAccess (no rate limit).
async fn openapi_h<A: Auth>(State(s): State<AppState>, mut parts: Parts) -> Response {
    match api_enabled(&s).await {
        Ok(true) => {}
        Ok(false) => return fail(StatusCode::FORBIDDEN, "The API is disabled"),
        Err(r) => return *r,
    }
    if !ruptime_auth::docs_pass(&ruptime_auth::client_ip(&s, &mut parts).await) {
        return fail(
            StatusCode::TOO_MANY_REQUESTS,
            ruptime_auth::RATE_LIMIT_MESSAGE,
        );
    }
    if !has_api_access::<A>(&s, &mut parts).await {
        tracing::warn!(target: "api-auth", "Failed API auth attempt: documentation requires a session or an API key");
        return fail(StatusCode::UNAUTHORIZED, "Missing or invalid API key");
    }
    Json(openapi_document()).into_response()
}

const DOCS_HTML: &str = include_str!("api_docs.html");

/// Upstream requireDocsAccess + the API reference page. Upstream loads a CDN-hosted renderer; this page is
/// self-contained, with the document embedded.
async fn docs_h<A: Auth>(State(s): State<AppState>, mut parts: Parts) -> Response {
    let text = |status: StatusCode, msg: &'static str| {
        (
            status,
            [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
            msg,
        )
            .into_response()
    };
    match api_enabled(&s).await {
        Ok(true) => {}
        Ok(false) => {
            return text(
                StatusCode::FORBIDDEN,
                "The API is disabled. Enable \"API\" in Settings -> General to use the API and this documentation.",
            );
        }
        Err(r) => return *r,
    }
    if !ruptime_auth::docs_pass(&ruptime_auth::client_ip(&s, &mut parts).await) {
        return text(
            StatusCode::TOO_MANY_REQUESTS,
            ruptime_auth::RATE_LIMIT_MESSAGE,
        );
    }
    if !has_api_access::<A>(&s, &mut parts).await {
        return text(
            StatusCode::UNAUTHORIZED,
            "Log in to ruptime to view the API documentation.",
        );
    }
    // `<` escaped so the JSON cannot close the script element.
    let doc = openapi_document().to_string().replace('<', "\\u003c");
    Html(DOCS_HTML.replace("/*OPENAPI*/null", &doc)).into_response()
}

// ---------- MCP (Streamable HTTP, stateless, JSON responses) ----------
// Two eras on one endpoint (spec 2026-07-28 basic/versioning, "dual-era server"): a request carrying
// `_meta` protocol version (or a modern MCP-Protocol-Version header) is served per 2026-07-28; anything
// else per the initialize-based revisions up to 2025-11-25. No session state is kept in either.

/// Initialize-based revisions, newest first; `initialize` answers with the client's version when listed.
const LEGACY_VERSIONS: [&str; 4] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// Per-request-metadata revisions.
const MODERN_VERSIONS: [&str; 1] = ["2026-07-28"];
const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
/// How long clients may cache discover / tools/list results: the tool set only changes with a release.
const TTL_MS: u64 = 3_600_000;

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

fn rpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

fn server_info_json() -> Value {
    json!({ "name": "ruptime", "version": env!("CARGO_PKG_VERSION") })
}

async fn mcp_h(State(s): State<AppState>, mut parts: Parts, body: axum::body::Bytes) -> Response {
    match setting_on(&s, "mcpEnabled", true).await {
        Ok(true) => {}
        Ok(false) => return fail(StatusCode::FORBIDDEN, "MCP is disabled"),
        Err(r) => return *r,
    }
    let caller = match check_api_key(&s, &mut parts, "mcp_read").await {
        Ok(k) => k,
        Err(r) => return *r,
    };
    let (method, headers) = (parts.method, parts.headers);
    // DNS rebinding guard required by the transport spec.
    let trust_proxy = ruptime_state::get_setting(&s.db, "trustProxy")
        .await
        .is_ok_and(|v| v == Some(Value::Bool(true)));
    if !origin_allowed(&headers, trust_proxy) {
        return (
            StatusCode::FORBIDDEN,
            Json(rpc_error(Value::Null, -32000, "Origin not allowed")),
        )
            .into_response();
    }
    if method != Method::POST {
        let mut res = (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(rpc_error(Value::Null, -32000, "Method not allowed.")),
        )
            .into_response();
        res.headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("POST"));
        return res;
    }
    let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(rpc_error(Value::Null, -32700, "Parse error")),
        )
            .into_response();
    };
    match mcp_message(&s, &caller, &headers, msg).await {
        Some((status, reply)) => (status, Json(reply)).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).map(|v| v.to_str().unwrap_or_default())
}

/// `=?base64?...?=` header values (2026-07-28 Streamable HTTP "Value Encoding"); `None` if undecodable.
fn decode_header_value(v: &str) -> Option<String> {
    use base64::Engine;
    match v
        .strip_prefix("=?base64?")
        .and_then(|r| r.strip_suffix("?="))
    {
        Some(b64) => base64::engine::general_purpose::STANDARD
            .decode(b64)
            .ok()
            .and_then(|b| String::from_utf8(b).ok()),
        None => Some(v.to_string()),
    }
}

/// UnsupportedProtocolVersionError (-32022), HTTP 400.
fn unsupported_version(id: Value, requested: &str) -> (StatusCode, Value) {
    let supported: Vec<&str> = MODERN_VERSIONS
        .iter()
        .chain(&LEGACY_VERSIONS)
        .copied()
        .collect();
    (
        StatusCode::BAD_REQUEST,
        json!({ "jsonrpc": "2.0", "id": id, "error": {
            "code": -32022,
            "message": "Unsupported protocol version",
            "data": { "supported": supported, "requested": requested },
        } }),
    )
}

/// 2026-07-28 Server Validation: headers mirror the body, else 400 HeaderMismatch (-32020).
fn validate_modern(
    headers: &HeaderMap,
    method: &str,
    params: &Value,
    id: &Value,
) -> Result<(), (StatusCode, Value)> {
    let mismatch = |msg: &str| (StatusCode::BAD_REQUEST, rpc_error(id.clone(), -32020, msg));
    let Some(version) = params
        .get("_meta")
        .and_then(|m| m.get(META_VERSION))
        .and_then(Value::as_str)
    else {
        return Err(mismatch(
            "Missing _meta io.modelcontextprotocol/protocolVersion",
        ));
    };
    match header_str(headers, "mcp-protocol-version") {
        None => return Err(mismatch("Missing MCP-Protocol-Version header")),
        Some(h) if h != version => {
            return Err(mismatch("MCP-Protocol-Version header does not match _meta"));
        }
        Some(_) => {}
    }
    if !MODERN_VERSIONS.contains(&version) {
        return Err(unsupported_version(id.clone(), version));
    }
    if header_str(headers, "mcp-method") != Some(method) {
        return Err(mismatch(
            "Mcp-Method header missing or does not match method",
        ));
    }
    if method == "tools/call" {
        let name = params.get("name").and_then(Value::as_str);
        let header = header_str(headers, "mcp-name").and_then(decode_header_value);
        if name.is_none() || header.as_deref() != name {
            return Err(mismatch(
                "Mcp-Name header missing or does not match params.name",
            ));
        }
    }
    Ok(())
}

/// One JSON-RPC message. `None`: a notification or response, answered with 202 and no body.
async fn mcp_message(
    s: &AppState,
    caller: &ruptime_auth::KeyAuth,
    headers: &HeaderMap,
    msg: Value,
) -> Option<(StatusCode, Value)> {
    let invalid = || {
        Some((
            StatusCode::BAD_REQUEST,
            rpc_error(Value::Null, -32600, "Invalid Request"),
        ))
    };
    let Value::Object(msg) = msg else {
        return invalid();
    };
    if msg.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return invalid();
    }
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        // A JSON-RPC response from the client: nothing to answer.
        return if msg.contains_key("id")
            && (msg.contains_key("result") || msg.contains_key("error"))
        {
            None
        } else {
            invalid()
        };
    };
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let header_version = header_str(headers, "mcp-protocol-version");
    let modern = params
        .get("_meta")
        .and_then(|m| m.get(META_VERSION))
        .is_some()
        || header_version.is_some_and(|v| MODERN_VERSIONS.contains(&v));
    let id_or_null = msg.get("id").cloned().unwrap_or(Value::Null);
    if modern {
        if let Err(e) = validate_modern(headers, method, &params, &id_or_null) {
            return Some(e);
        }
    } else if let Some(v) = header_version
        && !LEGACY_VERSIONS.contains(&v)
    {
        return Some(unsupported_version(id_or_null, v));
    }
    let id = msg.get("id")?.clone();
    if !(id.is_string() || id.is_i64() || id.is_u64()) {
        return invalid();
    }
    if modern {
        return Some(modern_request(s, caller, id, method, &params).await);
    }
    let reply = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|v| LEGACY_VERSIONS.contains(v))
                .unwrap_or(LEGACY_VERSIONS[0]);
            rpc_result(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "listChanged": false },
                        "prompts": { "listChanged": false },
                    },
                    "serverInfo": server_info_json(),
                }),
            )
        }
        "ping" => rpc_result(id, json!({})),
        "resources/list"
        | "resources/templates/list"
        | "resources/read"
        | "prompts/list"
        | "prompts/get" => match crate::mcp_tools::catalog(s, method, &params).await {
            Ok(r) => rpc_result(id, r),
            Err((code, msg)) => rpc_error(id, code, &msg),
        },
        "tools/list" => rpc_result(id, json!({ "tools": tool_list() })),
        "tools/call" => match call_tool(s, caller, &params).await {
            Ok(result) => rpc_result(id, result),
            Err(msg) => rpc_error(id, -32602, &msg),
        },
        _ => rpc_error(id, -32601, "Method not found"),
    };
    Some((StatusCode::OK, reply))
}

/// A 2026-07-28 request (headers already validated): results carry `resultType` and the server identity.
async fn modern_request(
    s: &AppState,
    caller: &ruptime_auth::KeyAuth,
    id: Value,
    method: &str,
    params: &Value,
) -> (StatusCode, Value) {
    let mut result = match method {
        "server/discover" => json!({
            "supportedVersions": MODERN_VERSIONS,
            "capabilities": { "tools": {}, "resources": {}, "prompts": {} },
            "ttlMs": TTL_MS,
            "cacheScope": "private",
        }),
        "tools/list" => json!({ "tools": tool_list(), "ttlMs": TTL_MS, "cacheScope": "private" }),
        "tools/call" => match call_tool(s, caller, params).await {
            Ok(r) => r,
            Err(msg) => return (StatusCode::OK, rpc_error(id, -32602, &msg)),
        },
        "ping" => json!({}),
        "resources/list"
        | "resources/templates/list"
        | "resources/read"
        | "prompts/list"
        | "prompts/get" => match crate::mcp_tools::catalog(s, method, params).await {
            Ok(r) => r,
            Err((code, msg)) => return (StatusCode::OK, rpc_error(id, code, &msg)),
        },
        // The transport requires 404 for an unimplemented method (this includes `initialize`).
        _ => {
            return (
                StatusCode::NOT_FOUND,
                rpc_error(id, -32601, "Method not found"),
            );
        }
    };
    if let Value::Object(r) = &mut result {
        r.insert("resultType".into(), json!("complete"));
        r.insert(
            "_meta".into(),
            json!({ "io.modelcontextprotocol/serverInfo": server_info_json() }),
        );
    }
    (StatusCode::OK, rpc_result(id, result))
}

fn tool_list() -> Vec<Value> {
    OPERATIONS
        .iter()
        .map(|(name, _, _, description, _)| {
            let props = if *name == "get_monitors" {
                filter_schema(false)
            } else {
                json!({})
            };
            json!({
                "name": name,
                "description": description,
                "inputSchema": { "type": "object", "properties": props },
            })
        })
        .chain(
            crate::mcp_tools::TOOLS
                .iter()
                .map(crate::mcp_tools::tool_json),
        )
        .collect()
}

/// CallToolResult with one pretty-JSON text block; `Err` (-32602) for an unknown tool.
async fn call_tool(
    s: &AppState,
    caller: &ruptime_auth::KeyAuth,
    params: &Value,
) -> std::result::Result<Value, String> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let args = params.get("arguments").unwrap_or(&Value::Null);
    let filter: Filter = match (name, args) {
        (_, Value::Null) => Filter::default(),
        ("get_monitors", _) => serde_json::from_value(args.clone())
            .map_err(|e| format!("Invalid arguments for get_monitors: {e}"))?,
        _ => serde_json::from_value(args.clone()).unwrap_or_default(),
    };
    let outcome = match resolve(s, name, &filter).await {
        None => crate::mcp_tools::call(s, caller, name, args).await,
        found => found,
    };
    match outcome {
        None => Err(format!("Tool {name} not found")),
        Some(Ok(payload)) => Ok(json!({ "content": [{
            "type": "text",
            "text": serde_json::to_string_pretty(&payload).unwrap_or_default(),
        }] })),
        Some(Err(e)) => {
            tracing::error!(target: "mcp", "tool {name} failed: {e:#}");
            Ok(
                json!({ "content": [{ "type": "text", "text": format!("{e:#}") }], "isError": true }),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn filter_narrows_then_pages() {
        let m = |id: i64, kind: &str, status: Value, tag: &str| json!({"id": id, "type": kind, "active": true, "status": status, "tags": [{"name": tag}]});
        let list = vec![
            m(1, "http", json!(0), "Prod"),
            m(2, "http", json!(1), "prod"),
            m(3, "dns", json!(0), "dev"),
            m(4, "http", Value::Null, "prod"),
        ];
        let ids = |(page, total): (Vec<Value>, usize)| {
            (
                page.iter()
                    .filter_map(|x| x["id"].as_i64())
                    .collect::<Vec<_>>(),
                total,
            )
        };
        let f = |q: &str| {
            Filter::from_query(&format!("/api/uptime?{q}").parse().expect("uri")).expect("filter")
        };
        assert_eq!(ids(f("").apply(list.clone())), (vec![1, 2, 3, 4], 4));
        assert_eq!(
            ids(f("tag=PROD&type=http").apply(list.clone())),
            (vec![1, 2, 4], 3)
        );
        assert_eq!(ids(f("status=0").apply(list.clone())), (vec![1, 3], 2));
        assert_eq!(
            ids(f("limit=2&offset=1").apply(list.clone())),
            (vec![2, 3], 4)
        );
        assert!(Filter::from_query(&"/x?limit=abc".parse().expect("uri")).is_err());
    }

    use super::*;

    #[test]
    fn host_of_drops_credentials_and_path() {
        let h = |k, u, n| host_of(k, u, n);
        assert_eq!(
            h(
                "http",
                Some("https://u:p@cloud.example.com:8443/x?t=1"),
                None
            )
            .as_deref(),
            Some("cloud.example.com")
        );
        // Hostname-based types report what they check, even with a leftover URL.
        assert_eq!(
            h("ping", Some("https://app.example/p"), Some("check.example")).as_deref(),
            Some("check.example")
        );
        assert_eq!(
            h("mqtt", None, Some("mqtts://broker.example:8883")).as_deref(),
            Some("broker.example")
        );
        assert_eq!(
            h("port", None, Some("10.0.0.5")).as_deref(),
            Some("10.0.0.5")
        );
        assert_eq!(h("http", Some("not a url"), Some("")), None);
    }

    #[test]
    fn monitor_host_reads_globalping_config() {
        let s = |v: &str| Some(v.to_string());
        // New globalping monitors keep the target only in config.
        assert_eq!(
            monitor_host(
                "globalping",
                Some("ping"),
                [None, None],
                [s("example.org"), None]
            )
            .as_deref(),
            Some("example.org")
        );
        // A ping subtype ignores a leftover URL; the http subtype uses its URL.
        assert_eq!(
            monitor_host(
                "globalping",
                None,
                [None, s("https://old.example/x")],
                [s("check.example"), None]
            )
            .as_deref(),
            Some("check.example")
        );
        assert_eq!(
            monitor_host(
                "globalping",
                Some("http"),
                [s("https://web.example/a"), None],
                [None, None]
            )
            .as_deref(),
            Some("web.example")
        );
        // Old globalping monitors still use the columns; other types ignore config.
        assert_eq!(
            monitor_host(
                "globalping",
                Some("dns"),
                [None, None],
                [None, s("legacy.example")]
            )
            .as_deref(),
            Some("legacy.example")
        );
        assert_eq!(
            monitor_host(
                "http",
                None,
                [s("https://cfg.example"), s("https://col.example")],
                [None, None]
            )
            .as_deref(),
            Some("col.example")
        );
    }

    #[test]
    fn api_key_is_the_last_word() {
        let h = |v: &str| {
            let mut m = HeaderMap::new();
            m.insert(
                header::AUTHORIZATION,
                HeaderValue::from_str(v).expect("header"),
            );
            m
        };
        assert_eq!(read_api_key(&h("Bearer uk1_abc")), Some("uk1_abc"));
        assert_eq!(read_api_key(&h("  uk1_abc  ")), Some("uk1_abc"));
        assert_eq!(read_api_key(&HeaderMap::new()), None);
        assert!(is_api_request(&h("Bearer x")));
        let mut both = h("Bearer x");
        both.insert(
            header::COOKIE,
            HeaderValue::from_static("ruptime_session=abc"),
        );
        assert!(!is_api_request(&both));
    }

    #[test]
    fn mcp_name_header_decoding() {
        assert_eq!(decode_header_value("get_info").as_deref(), Some("get_info"));
        assert_eq!(
            decode_header_value("=?base64?SGVsbG8sIOS4lueVjA==?=").as_deref(),
            Some("Hello, \u{4e16}\u{754c}")
        );
        assert_eq!(decode_header_value("=?base64?!!?="), None);
    }

    #[test]
    fn tree_walks_stop_at_cycles() {
        let row = |id, parent_id, active| Row {
            id,
            name: format!("m{id}"),
            kind: "http".into(),
            active,
            parent_id,
            interval: 60,
            weight: 0,
        };
        let rows = [
            row(1, None, false),
            row(2, Some(1), true),
            row(3, Some(2), true),
            row(4, Some(5), true),
            row(5, Some(4), true),
        ];
        let t = Tree::new(&rows);
        assert_eq!(t.descendants(1), [2, 3]);
        assert_eq!(t.path(3), ["m1", "m2", "m3"]);
        assert!(!t.parent_active(3));
        assert!(t.parent_active(1));
        assert_eq!(t.path(4), ["m5", "m4"]);
        assert_eq!(t.descendants(4), [5]);
    }
}
