//! Monitors, heartbeats, uptime and chart routes (upstream server.js add/editMonitor/deleteMonitor/...).
use std::collections::{BTreeMap, HashMap};

use crate::{Path, Query};
use axum::extract::State;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use ruptime_core::{
    ChartPoint, Heartbeat, JsonMap, LiveEvent, Monitor, MonitorTag, Page, Status, UptimeSummary,
};
use ruptime_state::{AppState, EngineCmd};
use serde::Deserialize;
use sqlx::postgres::PgRow;
use sqlx::types::Json as SqlJson;
use sqlx::{PgConnection, PgPool, Row};

use crate::{Auth, Body, Result, bad, emit, engine, gen_secret, not_found};

pub(crate) fn routes<A: Auth>() -> Router<AppState> {
    Router::new()
        .route("/api/monitors", get(list_h::<A>).post(create_h::<A>))
        .route("/api/check-domain", post(check_domain_h::<A>))
        .route(
            "/api/monitors/{id}",
            get(get_h::<A>).put(update_h::<A>).delete(delete_h::<A>),
        )
        .route("/api/monitors/{id}/pause", post(pause_h::<A>))
        .route("/api/monitors/{id}/resume", post(resume_h::<A>))
        .route(
            "/api/monitors/{id}/heartbeats",
            get(heartbeats_h::<A>).delete(clear_heartbeats_h::<A>),
        )
        .route(
            "/api/monitors/{id}/important-heartbeats",
            get(important_h::<A>),
        )
        .route("/api/monitors/{id}/events", delete(clear_events_h::<A>))
        .route("/api/monitors/{id}/uptime", get(monitor_uptime_h::<A>))
        .route("/api/monitors/{id}/domain-info", get(domain_info_h::<A>))
        .route("/api/monitors/{id}/chart", get(chart_h::<A>))
        .route("/api/monitors/{id}/screenshot", get(screenshot_h::<A>))
        .route("/api/monitors/{id}/push-example", get(push_example_h::<A>))
        .route("/api/push-examples", get(push_examples_h::<A>))
        .route("/api/heartbeats/latest", get(latest_h::<A>))
        .route("/api/important-heartbeats", get(important_all_h::<A>))
        .route("/api/dashboard/insights", get(insights_h::<A>))
        .route("/api/statistics", delete(clear_statistics_h::<A>))
        .route("/api/uptime", get(uptime_h::<A>))
}

/// Upstream MIN_INTERVAL_SECOND.
const MIN_INTERVAL: i32 = 1;
/// 24 days, the largest interval a JS timer can hold; kept as the upper bound.
const MAX_INTERVAL: i32 = 24 * 24 * 3600;
const PUSH_TOKEN_LENGTH: usize = 32;

const COLS: &str = "id, parent_id, name, description, type, active, interval, retry_interval, resend_interval, \
    max_retries, timeout, upside_down, url, hostname, port, weight, proxy_id, docker_host_id, remote_browser_id, \
    push_token, accepted_statuscodes, ignore_tls, expiry_notification, conditions, config, created_at";

fn from_row(r: &PgRow) -> sqlx::Result<Monitor> {
    Ok(Monitor {
        id: r.try_get("id")?,
        parent_id: r.try_get("parent_id")?,
        name: r.try_get("name")?,
        description: r.try_get("description")?,
        kind: r.try_get("type")?,
        active: r.try_get("active")?,
        interval: r.try_get("interval")?,
        retry_interval: r.try_get("retry_interval")?,
        resend_interval: r.try_get("resend_interval")?,
        max_retries: r.try_get("max_retries")?,
        timeout: r.try_get("timeout")?,
        upside_down: r.try_get("upside_down")?,
        url: r.try_get("url")?,
        hostname: r.try_get("hostname")?,
        port: r.try_get("port")?,
        weight: r.try_get("weight")?,
        proxy_id: r.try_get("proxy_id")?,
        docker_host_id: r.try_get("docker_host_id")?,
        remote_browser_id: r.try_get("remote_browser_id")?,
        push_token: r.try_get("push_token")?,
        accepted_statuscodes: r
            .try_get::<SqlJson<Vec<String>>, _>("accepted_statuscodes")?
            .0,
        ignore_tls: r.try_get("ignore_tls")?,
        expiry_notification: r.try_get("expiry_notification")?,
        conditions: r.try_get("conditions")?,
        config: r.try_get::<SqlJson<JsonMap>, _>("config")?.0,
        notification_ids: vec![],
        notification_delays: Default::default(),
        tags: vec![],
        path_name: None,
        group_names: vec![],
        created_at: Some(r.try_get("created_at")?),
    })
}

/// Fill `notification_ids`, `tags`, `path_name` and `group_names`.
async fn attach(conn: &mut PgConnection, monitors: &mut [Monitor]) -> sqlx::Result<()> {
    let ids: Vec<i64> = monitors.iter().map(|m| m.id).collect();
    let mut notifs: HashMap<i64, Vec<i64>> = HashMap::new();
    let mut delays: HashMap<i64, std::collections::BTreeMap<i64, i32>> = HashMap::new();
    for (mid, nid, delay) in sqlx::query_as::<_, (i64, i64, i32)>(
        "SELECT monitor_id, notification_id, delay_minutes FROM monitor_notifications WHERE monitor_id = ANY($1) ORDER BY notification_id",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?
    {
        notifs.entry(mid).or_default().push(nid);
        if delay > 0 {
            delays.entry(mid).or_default().insert(nid, delay);
        }
    }
    let mut tags: HashMap<i64, Vec<MonitorTag>> = HashMap::new();
    for (id, monitor_id, tag_id, name, color, value) in sqlx::query_as::<
        _,
        (i64, i64, i64, String, String, String),
    >(
        "SELECT mt.id, mt.monitor_id, mt.tag_id, t.name, t.color, mt.value FROM monitor_tags mt \
         JOIN tags t ON t.id = mt.tag_id WHERE mt.monitor_id = ANY($1) ORDER BY mt.id",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?
    {
        tags.entry(monitor_id).or_default().push(MonitorTag {
            id,
            monitor_id,
            tag_id,
            name,
            color,
            value,
        });
    }
    let tree: HashMap<i64, (String, Option<i64>)> =
        sqlx::query_as::<_, (i64, String, Option<i64>)>("SELECT id, name, parent_id FROM monitors")
            .fetch_all(&mut *conn)
            .await?
            .into_iter()
            .map(|(id, name, parent)| (id, (name, parent)))
            .collect();
    for m in monitors {
        m.notification_ids = notifs.remove(&m.id).unwrap_or_default();
        m.notification_delays = delays.remove(&m.id).unwrap_or_default();
        m.tags = tags.remove(&m.id).unwrap_or_default();
        let mut names = ancestors(&tree, m);
        names.push(m.name.clone());
        m.path_name = Some(names.join(" / "));
        names.pop();
        m.group_names = names;
    }
    Ok(())
}

/// Names of the ancestor groups, outermost first (upstream pathName without the monitor's own name).
/// Stops at a missing parent or a cycle.
fn ancestors(tree: &HashMap<i64, (String, Option<i64>)>, m: &Monitor) -> Vec<String> {
    let mut parts = vec![];
    let mut seen = vec![m.id];
    let mut next = m.parent_id;
    while let Some(id) = next {
        let Some((name, parent)) = tree.get(&id).filter(|_| !seen.contains(&id)) else {
            break;
        };
        parts.push(name.clone());
        seen.push(id);
        next = *parent;
    }
    parts.reverse();
    parts
}

async fn load(conn: &mut PgConnection, ids: Option<&[i64]>) -> Result<Vec<Monitor>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM monitors WHERE $1::bigint[] IS NULL OR id = ANY($1) ORDER BY weight DESC, name, id"
    )))
    .bind(ids)
    .fetch_all(&mut *conn)
    .await?;
    let mut list = rows
        .iter()
        .map(from_row)
        .collect::<sqlx::Result<Vec<_>>>()?;
    attach(conn, &mut list).await?;
    Ok(list)
}

pub(crate) async fn list(conn: &mut PgConnection) -> Result<Vec<Monitor>> {
    load(conn, None).await
}

pub(crate) async fn get_in(conn: &mut PgConnection, id: i64) -> Result<Monitor> {
    load(conn, Some(&[id]))
        .await?
        .pop()
        .ok_or_else(|| not_found("Monitor not found"))
}

pub(crate) async fn get_one(db: &PgPool, id: i64) -> Result<Monitor> {
    get_in(&mut *db.acquire().await?, id).await
}

/// Field checks that need no database (shared with backup import).
pub(crate) fn validate(state: &AppState, m: &mut Monitor) -> Result<()> {
    m.name = m.name.trim().to_string();
    if m.name.is_empty() {
        return Err(bad("Monitor name is required"));
    }
    if m.notification_delays
        .values()
        .any(|d| !(0..=10080).contains(d))
    {
        return Err(bad(
            "Notification delay must be between 0 and 10080 minutes",
        ));
    }
    if state.monitors.get(&m.kind).is_none() {
        return Err(bad(format!("Unknown monitor type: {}", m.kind)));
    }
    if m.interval < MIN_INTERVAL {
        return Err(bad(format!(
            "Interval cannot be less than {MIN_INTERVAL} seconds"
        )));
    }
    if m.interval > MAX_INTERVAL {
        return Err(bad(format!(
            "Interval cannot be more than {MAX_INTERVAL} seconds"
        )));
    }
    if m.retry_interval < MIN_INTERVAL {
        return Err(bad(format!(
            "Retry interval cannot be less than {MIN_INTERVAL} seconds"
        )));
    }
    if m.retry_interval > MAX_INTERVAL {
        return Err(bad(format!(
            "Retry interval cannot be more than {MAX_INTERVAL} seconds"
        )));
    }
    if m.max_retries < 0 || m.resend_interval < 0 || m.timeout < 0.0 {
        return Err(bad(
            "Retries, resend interval and timeout cannot be negative",
        ));
    }
    if m.port.is_some_and(|p| !(0..=65535).contains(&p)) {
        return Err(bad("Invalid port"));
    }
    common_checks(m)?;
    ruptime_monitors_svc::validate(m).map_err(|e| bad(format!("{e:#}")))?;
    if m.kind == "push" && m.push_token.as_deref().is_none_or(str::is_empty) {
        m.push_token = Some(gen_secret(PUSH_TOKEN_LENGTH));
    }
    Ok(())
}

/// Upstream `RESPONSE_BODY_LENGTH_MAX`.
const RESPONSE_BODY_LENGTH_MAX: f64 = 1024.0 * 1024.0;

/// Config value as a number (the form sends numbers, older clients strings); `None` when unset or empty.
fn cfg_num(m: &Monitor, key: &str) -> Option<f64> {
    match m.config.get(key)? {
        serde_json::Value::Number(n) => n.as_f64(),
        serde_json::Value::String(s) if !s.trim().is_empty() => {
            Some(s.trim().parse().unwrap_or(f64::NAN))
        }
        _ => None,
    }
}

/// The save-time checks of upstream `Monitor.validate()` (model/monitor.js) for fields every type shares
/// and for ping; the remaining type-specific ones live in `ruptime_monitors_svc::validate`.
fn common_checks(m: &mut Monitor) -> Result<()> {
    if let Some(len) = cfg_num(m, "responseMaxLength") {
        if len.is_nan() || len < 0.0 {
            return Err(bad("Response max length cannot be less than 0"));
        }
        if len > RESPONSE_BODY_LENGTH_MAX {
            return Err(bad(format!(
                "Response max length cannot be more than {RESPONSE_BODY_LENGTH_MAX} bytes"
            )));
        }
    }
    if let Some(h) = m.config.get("headers").and_then(|v| v.as_str())
        && !h.trim().is_empty()
    {
        serde_json::from_str::<serde_json::Value>(h)
            .map_err(|e| bad(format!("Headers must be valid JSON: {e}")))?;
    }
    if m.kind == "ping" {
        let out_of = |key: &str, min: f64, max: f64| {
            cfg_num(m, key).is_some_and(|v| v != 0.0 && !(min..=max).contains(&v))
        };
        if out_of("packetSize", 1.0, 65500.0) {
            return Err(bad("Packet size must be between 1 and 65500 (default: 56)"));
        }
        if out_of("ping_per_request_timeout", 1.0, 60.0) {
            return Err(bad(
                "Per-ping timeout must be between 1 and 60 seconds (default: 2)",
            ));
        }
        if out_of("ping_count", 1.0, 100.0) {
            return Err(bad(
                "Echo requests count must be between 1 and 100 (default: 1)",
            ));
        }
        if m.timeout != 0.0 {
            let global = m.timeout.round();
            let per_ping = cfg_num(m, "ping_per_request_timeout").unwrap_or(0.0);
            if global < per_ping || !(1.0..=300.0).contains(&global) {
                return Err(bad(
                    "Timeout must be between 1 and 300 seconds (default: 10)",
                ));
            }
            m.timeout = global;
        }
    }
    Ok(())
}

/// All descendant ids of a monitor (upstream Monitor.getAllChildrenIDs).
async fn descendants(db: &PgPool, id: i64) -> sqlx::Result<Vec<i64>> {
    sqlx::query_scalar(
        "WITH RECURSIVE d AS (SELECT id FROM monitors WHERE parent_id = $1 \
         UNION SELECT m.id FROM monitors m JOIN d ON m.parent_id = d.id) SELECT id FROM d",
    )
    .bind(id)
    .fetch_all(db)
    .await
}

async fn check_parent(db: &PgPool, m: &Monitor) -> Result<()> {
    let Some(parent) = m.parent_id else {
        return Ok(());
    };
    if parent == m.id || (m.id != 0 && descendants(db, m.id).await?.contains(&parent)) {
        return Err(bad("Invalid Monitor Group"));
    }
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM monitors WHERE id = $1)")
        .bind(parent)
        .fetch_one(db)
        .await?;
    if !exists {
        return Err(bad("Parent monitor not found"));
    }
    Ok(())
}

/// Insert (`id` None) or update a monitor row and replace its notifications and tags. Returns the id.
pub(crate) async fn save(
    conn: &mut PgConnection,
    m: &Monitor,
    id: Option<i64>,
) -> sqlx::Result<i64> {
    // $1..$23 are shared; $24 is `active` on insert and the id on update.
    // Edits never write `active`: a concurrent pause must not be undone.
    let sql = match id {
        None => {
            "INSERT INTO monitors (parent_id, name, description, type, interval, retry_interval,             resend_interval, max_retries, timeout, upside_down, url, hostname, port, weight, proxy_id, docker_host_id,             remote_browser_id, push_token, accepted_statuscodes, ignore_tls, expiry_notification, conditions, config,             active)             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24) RETURNING id"
        }
        Some(_) => {
            "UPDATE monitors SET parent_id=$1, name=$2, description=$3, type=$4, interval=$5,             retry_interval=$6, resend_interval=$7, max_retries=$8, timeout=$9, upside_down=$10, url=$11, hostname=$12,             port=$13, weight=$14, proxy_id=$15, docker_host_id=$16, remote_browser_id=$17, push_token=$18,             accepted_statuscodes=$19, ignore_tls=$20, expiry_notification=$21, conditions=$22, config=$23             WHERE id=$24 RETURNING id"
        }
    };
    let q = sqlx::query_scalar(sql)
        .bind(m.parent_id)
        .bind(&m.name)
        .bind(&m.description)
        .bind(&m.kind)
        .bind(m.interval)
        .bind(m.retry_interval)
        .bind(m.resend_interval)
        .bind(m.max_retries)
        .bind(m.timeout)
        .bind(m.upside_down)
        .bind(&m.url)
        .bind(&m.hostname)
        .bind(m.port)
        .bind(m.weight)
        .bind(m.proxy_id)
        .bind(m.docker_host_id)
        .bind(m.remote_browser_id)
        .bind(&m.push_token)
        .bind(SqlJson(&m.accepted_statuscodes))
        .bind(m.ignore_tls)
        .bind(m.expiry_notification)
        .bind(&m.conditions)
        .bind(SqlJson(&m.config));
    let id: i64 = match id {
        Some(id) => q.bind(id),
        None => q.bind(m.active),
    }
    .fetch_one(&mut *conn)
    .await?;
    // ON CONFLICT DO UPDATE refuses to touch a row twice: duplicates (two same-named channels in a
    // backup remap to one, or API input) would fail the save.
    let mut ids = m.notification_ids.clone();
    ids.sort_unstable();
    ids.dedup();
    // Upsert, not replace: a kept link keeps its alert state, so the recovery still reaches it.
    sqlx::query(
        "DELETE FROM monitor_notifications WHERE monitor_id = $1 AND NOT notification_id = ANY($2)",
    )
    .bind(id)
    .bind(&ids)
    .execute(&mut *conn)
    .await?;
    let delays: Vec<i32> = ids
        .iter()
        .map(|n| m.notification_delays.get(n).copied().unwrap_or(0))
        .collect();
    sqlx::query(
        "INSERT INTO monitor_notifications (monitor_id, notification_id, delay_minutes)
         SELECT $1, n, d FROM unnest($2::bigint[], $3::int[]) AS t(n, d)
         ON CONFLICT (monitor_id, notification_id) DO UPDATE SET delay_minutes = EXCLUDED.delay_minutes",
    )
    .bind(id)
    .bind(&ids)
    .bind(&delays)
    .execute(&mut *conn)
    .await?;
    sqlx::query("DELETE FROM monitor_tags WHERE monitor_id = $1")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    let tag_ids: Vec<i64> = m.tags.iter().map(|t| t.tag_id).collect();
    let values: Vec<&str> = m.tags.iter().map(|t| t.value.as_str()).collect();
    sqlx::query("INSERT INTO monitor_tags (monitor_id, tag_id, value) SELECT $1, t, v FROM unnest($2::bigint[], $3::text[]) AS x(t, v)")
        .bind(id)
        .bind(&tag_ids)
        .bind(&values)
        .execute(&mut *conn)
        .await?;
    Ok(id)
}

pub(crate) async fn create(state: &AppState, mut m: Monitor) -> Result<Monitor> {
    m.id = 0;
    validate(state, &mut m)?;
    check_parent(&state.db, &m).await?;
    let mut tx = state.db.begin().await?;
    let id = save(&mut tx, &m, None).await?;
    tx.commit().await?;
    let m = get_one(&state.db, id).await?;
    if m.active {
        engine(state, EngineCmd::Restart(id));
    }
    emit(state, LiveEvent::MonitorChanged(m.clone()));
    Ok(m)
}

pub(crate) async fn update(state: &AppState, id: i64, mut m: Monitor) -> Result<Monitor> {
    let old = get_one(&state.db, id).await?;
    m.id = id;
    validate(state, &mut m)?;
    check_parent(&state.db, &m).await?;
    let mut tx = state.db.begin().await?;
    save(&mut tx, &m, Some(id)).await?;
    // A group turned into a non-group releases its children.
    let unlinked: Vec<i64> = if old.kind == "group" && m.kind != "group" {
        sqlx::query_scalar("UPDATE monitors SET parent_id = NULL WHERE parent_id = $1 RETURNING id")
            .bind(id)
            .fetch_all(&mut *tx)
            .await?
    } else {
        vec![]
    };
    tx.commit().await?;
    let m = get_one(&state.db, id).await?;
    engine(
        state,
        if m.active {
            EngineCmd::Restart(id)
        } else {
            EngineCmd::Stop(id)
        },
    );
    emit(state, LiveEvent::MonitorChanged(m.clone()));
    emit_changed(state, &unlinked).await?;
    Ok(m)
}

pub(crate) async fn emit_changed(state: &AppState, ids: &[i64]) -> Result<()> {
    // One load for all ids: a large group pause would otherwise re-read the tree per child.
    for m in load(&mut *state.db.acquire().await?, Some(ids)).await? {
        emit(state, LiveEvent::MonitorChanged(m));
    }
    Ok(())
}

pub(crate) async fn remove(state: &AppState, id: i64, delete_children: bool) -> Result<()> {
    let m = get_one(&state.db, id).await?;
    let (deleted, unlinked) = if m.kind == "group" && delete_children {
        let mut ids = descendants(&state.db, id).await?;
        ids.push(id);
        (ids, vec![])
    } else {
        let children: Vec<i64> = sqlx::query_scalar("SELECT id FROM monitors WHERE parent_id = $1")
            .bind(id)
            .fetch_all(&state.db)
            .await?;
        (vec![id], children)
    };
    // parent_id is ON DELETE SET NULL, which unlinks the children of a deleted group.
    sqlx::query("DELETE FROM monitors WHERE id = ANY($1)")
        .bind(&deleted)
        .execute(&state.db)
        .await?;
    for &d in &deleted {
        engine(state, EngineCmd::Stop(d));
        emit(state, LiveEvent::MonitorDeleted { id: d });
    }
    emit_changed(state, &unlinked).await
}

/// Pause / resume changes only the monitor's own `active`; for a group the engine stops / starts the
/// descendants (Revision 3), so children keep their own paused state.
pub(crate) async fn set_active(state: &AppState, id: i64, active: bool) -> Result<()> {
    let res = sqlx::query("UPDATE monitors SET active = $2 WHERE id = $1")
        .bind(id)
        .bind(active)
        .execute(&state.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(not_found("Monitor not found"));
    }
    engine(
        state,
        if active {
            EngineCmd::Restart(id)
        } else {
            EngineCmd::Stop(id)
        },
    );
    emit_changed(state, &[id]).await
}

const HB_COLS: &str =
    "id, monitor_id, status, msg, time, ping, duration, important, retries, down_count";
/// Per-monitor reads also carry the saved response body; bulk lists never do (size).
const HB_COLS_RESPONSE: &str =
    "id, monitor_id, status, msg, time, ping, duration, important, retries, down_count, response";

fn hb_from_row(r: &PgRow) -> sqlx::Result<Heartbeat> {
    let status: i16 = r.try_get("status")?;
    let response = match r.try_get("response") {
        Ok(v) => v,
        Err(sqlx::Error::ColumnNotFound(_)) => None,
        Err(e) => return Err(e),
    };
    Ok(Heartbeat {
        id: r.try_get("id")?,
        monitor_id: r.try_get("monitor_id")?,
        status: Status::try_from(status).map_err(|e| sqlx::Error::Decode(e.into()))?,
        msg: r.try_get("msg")?,
        time: r.try_get("time")?,
        ping: r.try_get("ping")?,
        duration: r.try_get("duration")?,
        important: r.try_get("important")?,
        retries: r.try_get("retries")?,
        down_count: r.try_get("down_count")?,
        response,
        notice: None,
    })
}

async fn ensure_exists(db: &PgPool, id: i64) -> Result<()> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM monitors WHERE id = $1)")
        .bind(id)
        .fetch_one(db)
        .await?;
    if exists {
        Ok(())
    } else {
        Err(not_found("Monitor not found"))
    }
}

pub(crate) async fn heartbeats(
    db: &PgPool,
    id: i64,
    limit: i64,
    before: Option<DateTime<Utc>>,
) -> Result<Vec<Heartbeat>> {
    ensure_exists(db, id).await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {HB_COLS_RESPONSE} FROM heartbeats WHERE monitor_id = $1 AND ($2::timestamptz IS NULL OR time < $2) \
         ORDER BY time DESC, id DESC LIMIT $3"
    )))
    .bind(id)
    .bind(before)
    .bind(limit.clamp(1, 1000))
    .fetch_all(db)
    .await?;
    Ok(rows.iter().map(hb_from_row).collect::<sqlx::Result<_>>()?)
}

/// Upstream getMonitorBeats: every beat of the last `hours` hours, oldest first.
pub(crate) async fn heartbeats_since(db: &PgPool, id: i64, hours: i64) -> Result<Vec<Heartbeat>> {
    if !(1..=8760).contains(&hours) {
        return Err(bad("Invalid period."));
    }
    ensure_exists(db, id).await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {HB_COLS_RESPONSE} FROM heartbeats WHERE monitor_id = $1 AND time > now() - make_interval(hours => $2) \
         ORDER BY time, id"
    )))
    .bind(id)
    .bind(hours as i32)
    .fetch_all(db)
    .await?;
    Ok(rows.iter().map(hb_from_row).collect::<sqlx::Result<_>>()?)
}

pub(crate) async fn important(
    db: &PgPool,
    id: Option<i64>,
    page: i64,
    per_page: i64,
) -> Result<Page<Heartbeat>> {
    if let Some(id) = id {
        ensure_exists(db, id).await?;
    }
    let per_page = per_page.clamp(1, 100);
    let offset = (page.max(1) - 1).saturating_mul(per_page);
    let total: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM heartbeats WHERE ($1::bigint IS NULL OR monitor_id = $1) AND important")
            .bind(id)
            .fetch_one(db)
            .await?;
    let cols = if id.is_some() {
        HB_COLS_RESPONSE
    } else {
        HB_COLS
    };
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {cols} FROM heartbeats WHERE ($1::bigint IS NULL OR monitor_id = $1) AND important ORDER BY time DESC, id DESC LIMIT $2 OFFSET $3"
    )))
    .bind(id)
    .bind(per_page)
    .bind(offset)
    .fetch_all(db)
    .await?;
    Ok(Page {
        items: rows.iter().map(hb_from_row).collect::<sqlx::Result<_>>()?,
        total,
    })
}

/// Last `limit` (at most 100) beats of every monitor, oldest first; the cap keeps the reply bounded at 10k monitors.
pub(crate) async fn latest(db: &PgPool, limit: i64) -> Result<BTreeMap<String, Vec<Heartbeat>>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT h.* FROM monitors m CROSS JOIN LATERAL (SELECT {HB_COLS} FROM heartbeats WHERE monitor_id = m.id \
         ORDER BY time DESC, id DESC LIMIT $1) h ORDER BY h.monitor_id, h.time, h.id"
    )))
    .bind(limit.clamp(1, 100))
    .fetch_all(db)
    .await?;
    let mut map: BTreeMap<String, Vec<Heartbeat>> = BTreeMap::new();
    for r in &rows {
        let hb = hb_from_row(r)?;
        map.entry(hb.monitor_id.to_string()).or_default().push(hb);
    }
    Ok(map)
}

/// Upstream UptimeCalculator.clearStatistics(+All): heartbeats and aggregates; restarts active monitors.
pub(crate) async fn clear_statistics(state: &AppState, id: Option<i64>) -> Result<()> {
    if let Some(id) = id {
        ensure_exists(&state.db, id).await?;
    }
    let mut tx = state.db.begin().await?;
    for table in ["heartbeats", "stat_minutely", "stat_hourly", "stat_daily"] {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "DELETE FROM {table} WHERE $1::bigint IS NULL OR monitor_id = $1"
        )))
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    let active: Vec<i64> = sqlx::query_scalar(
        "SELECT id FROM monitors WHERE active AND ($1::bigint IS NULL OR id = $1)",
    )
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    for a in active {
        engine(state, EngineCmd::Restart(a));
    }
    Ok(())
}

pub(crate) async fn clear_events(db: &PgPool, id: i64) -> Result<()> {
    ensure_exists(db, id).await?;
    sqlx::query("UPDATE heartbeats SET msg = '', important = FALSE WHERE monitor_id = $1")
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub(crate) async fn uptime_all(db: &PgPool) -> Result<Vec<UptimeSummary>> {
    let ids: Vec<i64> = sqlx::query_scalar("SELECT id FROM monitors ORDER BY id")
        .fetch_all(db)
        .await?;
    Ok(ruptime_engine::uptime::summary_many(db, &ids)
        .await?
        .into_iter()
        .map(|s| s.uptime)
        .collect())
}

// ---------- handlers ----------

/// API-key requests get the public API payload (upstream openAPIRouter GET /api/monitors), sessions the full list.
async fn list_h<A: Auth>(State(s): State<AppState>, mut parts: Parts) -> Response {
    if crate::public_api::is_api_request(&parts.headers) {
        return crate::public_api::monitors(&s, &mut parts).await;
    }
    if let Err(r) = A::from_request_parts(&mut parts, &s).await {
        return r.into_response();
    }
    full_list(&s).await.into_response()
}

async fn full_list(s: &AppState) -> Result<Json<Vec<Monitor>>> {
    Ok(Json(list(&mut *s.db.acquire().await?).await?))
}

async fn create_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Body(m): Body<Monitor>,
) -> Result<Json<Monitor>> {
    Ok(Json(create(&s, m).await?))
}

async fn get_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Monitor>> {
    Ok(Json(get_one(&s.db, id).await?))
}

async fn update_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Body(m): Body<Monitor>,
) -> Result<Json<Monitor>> {
    Ok(Json(update(&s, id, m).await?))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct DeleteQuery {
    delete_children: bool,
}

async fn delete_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<DeleteQuery>,
) -> Result<StatusCode> {
    remove(&s, id, q.delete_children).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Upstream `checkDomain`: whether the (unsaved) monitor's target supports domain expiry.
async fn check_domain_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Body(m): Body<Monitor>,
) -> Json<serde_json::Value> {
    use ruptime_engine::domain_expiry::{IANA_RDAP_DNS, check_support};
    Json(match check_support(&s.http, IANA_RDAP_DNS, &m).await {
        Ok(support) => {
            serde_json::json!({"ok": true, "domain": support.domain, "tld": support.tld})
        }
        Err(e) => serde_json::json!({"ok": false, "msg": e.key, "msgi18n": true, "meta": e.meta}),
    })
}

async fn pause_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    set_active(&s, id, false).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn resume_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    set_active(&s, id, true).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct BeatsQuery {
    limit: Option<i64>,
    before: Option<DateTime<Utc>>,
    hours: Option<i64>,
}

async fn heartbeats_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<BeatsQuery>,
) -> Result<Json<Vec<Heartbeat>>> {
    Ok(Json(match q.hours {
        Some(h) => heartbeats_since(&s.db, id, h).await?,
        None => heartbeats(&s.db, id, q.limit.unwrap_or(100), q.before).await?,
    }))
}

#[derive(Deserialize)]
struct PageQuery {
    page: Option<i64>,
    per_page: Option<i64>,
}

async fn important_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<PageQuery>,
) -> Result<Json<Page<Heartbeat>>> {
    Ok(Json(
        important(
            &s.db,
            Some(id),
            q.page.unwrap_or(1),
            q.per_page.unwrap_or(25),
        )
        .await?,
    ))
}

#[derive(Deserialize)]
struct EventsQuery {
    page: Option<i64>,
    per_page: Option<i64>,
    /// Comma-separated status numbers (0 down, 1 up, 2 pending, 3 maintenance).
    status: Option<String>,
    /// A group: its monitors and every monitor below it.
    group: Option<i64>,
    /// Only the last this many hours.
    hours: Option<i64>,
}

async fn important_all_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Query(q): Query<EventsQuery>,
) -> Result<Json<Page<Heartbeat>>> {
    let status: Option<Vec<i16>> = q
        .status
        .as_deref()
        .filter(|v| !v.is_empty())
        .map(|v| {
            v.split(',')
                .map(|x| x.trim().parse().map_err(|_| bad("Invalid status filter.")))
                .collect::<Result<_>>()
        })
        .transpose()?;
    let since = q
        .hours
        .filter(|h| *h > 0)
        .map(|h| Utc::now() - chrono::Duration::hours(h.min(24 * 366)));
    let per_page = q.per_page.unwrap_or(25).clamp(1, 100);
    let offset = (q.page.unwrap_or(1).max(1) - 1).saturating_mul(per_page);
    // UNION (not ALL) ends a parent cycle.
    let filter = "important AND ($1::smallint[] IS NULL OR status = ANY($1)) \
         AND ($2::bigint IS NULL OR monitor_id IN (WITH RECURSIVE d(id) AS (SELECT $2::bigint \
             UNION SELECT m.id FROM monitors m JOIN d ON m.parent_id = d.id) SELECT id FROM d)) \
         AND ($3::timestamptz IS NULL OR time >= $3)";
    let total: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM heartbeats WHERE {filter}"
    )))
    .bind(&status)
    .bind(q.group)
    .bind(since)
    .fetch_one(&s.db)
    .await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {HB_COLS} FROM heartbeats WHERE {filter} ORDER BY time DESC, id DESC LIMIT $4 OFFSET $5"
    )))
    .bind(&status)
    .bind(q.group)
    .bind(since)
    .bind(per_page)
    .bind(offset)
    .fetch_all(&s.db)
    .await?;
    Ok(Json(Page {
        items: rows.iter().map(hb_from_row).collect::<sqlx::Result<_>>()?,
        total,
    }))
}

/// Dashboard widgets: status counts an hour ago (for trends), the monitors that changed state most
/// in 24 h, and domains whose registration lapses within 60 days.
async fn insights_h<A: Auth>(_: A, State(s): State<AppState>) -> Result<Json<serde_json::Value>> {
    let hour_ago: Vec<(i16, i64)> = sqlx::query_as(
        // Monitors without a beat an hour ago (new ones) count with their current status: no false trend.
        "SELECT COALESCE(h.status, n.status) AS st, COUNT(*) FROM monitors m
         LEFT JOIN LATERAL (
             SELECT status FROM heartbeats WHERE monitor_id = m.id AND time <= now() - interval '1 hour'
             ORDER BY time DESC LIMIT 1) h ON true
         LEFT JOIN LATERAL (
             SELECT status FROM heartbeats WHERE monitor_id = m.id ORDER BY time DESC LIMIT 1) n ON true
         WHERE m.active AND COALESCE(h.status, n.status) IS NOT NULL GROUP BY st",
    )
    .fetch_all(&s.db)
    .await?;
    let count = |st: i16| {
        hour_ago
            .iter()
            .find(|(s, _)| *s == st)
            .map_or(0, |(_, n)| *n)
    };
    let flapping: Vec<(i64, i64)> = sqlx::query_as(
        "SELECT monitor_id, COUNT(*) FROM heartbeats WHERE important AND time > now() - interval '24 hours'
         GROUP BY monitor_id HAVING COUNT(*) >= 3 ORDER BY COUNT(*) DESC, monitor_id LIMIT 10",
    )
    .fetch_all(&s.db)
    .await?;
    let soon: Vec<(String, DateTime<Utc>)> = sqlx::query_as(
        "SELECT domain, expiry FROM domain_expiry WHERE expiry IS NOT NULL
         AND expiry < now() + interval '60 days' ORDER BY expiry LIMIT 20",
    )
    .fetch_all(&s.db)
    .await?;
    let mut domains = Vec::new();
    if !soon.is_empty() {
        let mut conn = s.db.acquire().await?;
        let mut by_domain: std::collections::HashMap<String, Vec<i64>> =
            soon.iter().map(|(d, _)| (d.clone(), Vec::new())).collect();
        for m in list(&mut conn).await? {
            if let Some(ids) =
                ruptime_engine::domain_expiry::domain_of(&m).and_then(|d| by_domain.get_mut(&d))
            {
                ids.push(m.id);
            }
        }
        for (domain, expiry) in soon {
            let ids = by_domain.remove(&domain).unwrap_or_default();
            domains.push(serde_json::json!({
                "domain": domain,
                "expiresOn": expiry,
                "daysRemaining": (expiry - Utc::now()).num_days(),
                "monitorIds": ids,
            }));
        }
    }
    Ok(Json(serde_json::json!({
        "statusHourAgo": { "down": count(0), "up": count(1), "pending": count(2), "maintenance": count(3) },
        "flapping": flapping.iter().map(|(id, n)| serde_json::json!({ "monitorId": id, "changes": n })).collect::<Vec<_>>(),
        "domains": domains,
    })))
}

#[derive(Deserialize)]
struct LimitQuery {
    limit: Option<i64>,
    /// The web UI's snapshot form, see `SlimBeat`.
    #[serde(default)]
    compact: bool,
}

/// A snapshot beat for the monitor list: no monitor id (the map key has it), default values left out
/// and the message cut, which keeps the snapshot small with thousands of monitors. The detail page
/// loads full beats.
#[derive(serde::Serialize)]
struct SlimBeat<'a> {
    id: i64,
    status: Status,
    #[serde(skip_serializing_if = "str::is_empty")]
    msg: &'a str,
    time: DateTime<Utc>,
    #[serde(skip_serializing_if = "Option::is_none")]
    ping: Option<f64>,
    #[serde(skip_serializing_if = "is_zero")]
    duration: i32,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    important: bool,
    #[serde(skip_serializing_if = "is_zero")]
    retries: i32,
    #[serde(skip_serializing_if = "is_zero")]
    down_count: i32,
}

/// Characters of a message kept in the compact snapshot.
const SLIM_MSG: usize = 200;

fn is_zero(v: &i32) -> bool {
    *v == 0
}

impl<'a> From<&'a Heartbeat> for SlimBeat<'a> {
    fn from(b: &'a Heartbeat) -> Self {
        let cut = b
            .msg
            .char_indices()
            .nth(SLIM_MSG)
            .map_or(b.msg.len(), |(i, _)| i);
        SlimBeat {
            id: b.id,
            status: b.status,
            msg: &b.msg[..cut],
            time: b.time,
            ping: b.ping,
            duration: b.duration,
            important: b.important,
            retries: b.retries,
            down_count: b.down_count,
        }
    }
}

async fn latest_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Query(q): Query<LimitQuery>,
) -> Result<Response> {
    let map = latest(&s.db, q.limit.unwrap_or(100)).await?;
    if !q.compact {
        return Ok(Json(map).into_response());
    }
    let slim: BTreeMap<&str, Vec<SlimBeat>> = map
        .iter()
        .map(|(k, v)| (k.as_str(), v.iter().map(SlimBeat::from).collect()))
        .collect();
    Ok(Json(slim).into_response())
}

async fn clear_heartbeats_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    clear_statistics(&s, Some(id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn clear_events_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    clear_events(&s.db, id).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn clear_statistics_h<A: Auth>(_: A, State(s): State<AppState>) -> Result<StatusCode> {
    clear_statistics(&s, None).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// API-key requests get the status list for dashboards (`{ok, uptime}`), sessions the uptime summaries.
async fn uptime_h<A: Auth>(State(s): State<AppState>, mut parts: Parts) -> Response {
    if crate::public_api::is_api_request(&parts.headers) {
        return crate::public_api::uptime(&s, &mut parts).await;
    }
    if let Err(r) = A::from_request_parts(&mut parts, &s).await {
        return r.into_response();
    }
    match uptime_all(&s.db).await {
        Ok(u) => Json(u).into_response(),
        Err(e) => e.into_response(),
    }
}

async fn monitor_uptime_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<UptimeSummary>> {
    ensure_exists(&s.db, id).await?;
    Ok(Json(ruptime_engine::uptime::summary(&s.db, id).await?))
}

/// Cached domain expiry for the Details page (upstream `domainInfo` socket event): `{expiresOn, daysRemaining}`,
/// or `null` when unsupported or unknown.
async fn domain_info_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<serde_json::Value>> {
    let m = get_one(&s.db, id).await?;
    Ok(Json(
        match ruptime_engine::domain_expiry::cached_info(&s.db, &m).await? {
            Some((expires_on, days)) => {
                serde_json::json!({ "expiresOn": expires_on, "daysRemaining": days })
            }
            None => serde_json::Value::Null,
        },
    ))
}

/// Last real-browser screenshot, written by the check to `<data_dir>/screenshots/<id>.png`.
/// Not for `<img>`: the analytics script of a status page could read its pixels, and a policy cannot block images
/// by path.
async fn screenshot_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
    headers: axum::http::HeaderMap,
) -> Result<axum::response::Response> {
    use axum::http::header;
    use axum::response::IntoResponse;
    // Browsers leave out Sec-Fetch-Dest on plain HTTP, but always ask for images first here.
    if headers.get("sec-fetch-dest").is_some_and(|v| v == "image")
        || headers
            .get(header::ACCEPT)
            .is_some_and(|v| v.as_bytes().starts_with(b"image/"))
    {
        return Err(bad("Load the screenshot with fetch"));
    }
    let path = std::path::Path::new(&s.config.data_dir)
        .join("screenshots")
        .join(format!("{id}.png"));
    match tokio::fs::read(&path).await {
        Ok(png) => Ok((
            [
                (header::CONTENT_TYPE, "image/png"),
                (header::CACHE_CONTROL, "no-store"),
            ],
            png,
        )
            .into_response()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Err(not_found("Screenshot not found"))
        }
        Err(e) => Err(crate::Error::Internal(e.into())),
    }
}

/// Upstream extra/push-examples (MIT, see LICENSE-THIRD-PARTY): `(id, name, code)`, names as in the
/// upstream language picker.
const PUSH_EXAMPLES: &[(&str, &str, &str)] = &[
    (
        "csharp",
        "C#",
        include_str!("../push-examples/csharp/index.cs"),
    ),
    ("go", "Go", include_str!("../push-examples/go/index.go")),
    (
        "java",
        "Java",
        include_str!("../push-examples/java/index.java"),
    ),
    (
        "javascript-fetch",
        "JavaScript (fetch)",
        include_str!("../push-examples/javascript-fetch/index.js"),
    ),
    ("php", "PHP", include_str!("../push-examples/php/index.php")),
    (
        "python",
        "Python",
        include_str!("../push-examples/python/index.py"),
    ),
    (
        "typescript-fetch",
        "TypeScript (fetch)",
        include_str!("../push-examples/typescript-fetch/index.ts"),
    ),
    (
        "bash-curl",
        "Bash (curl)",
        include_str!("../push-examples/bash-curl/index.sh"),
    ),
    (
        "powershell",
        "PowerShell",
        include_str!("../push-examples/powershell/index.ps1"),
    ),
    (
        "docker",
        "Docker",
        include_str!("../push-examples/docker/index.sh"),
    ),
];

const PUSH_URL_PLACEHOLDER: &str = "https://example.com/api/push/key?status=up&msg=OK&ping=";

/// Upstream Details.vue loadPushExample: the first "60" becomes the interval, the placeholder the push URL.
pub(crate) fn push_example(language: &str, base_url: &str, m: &Monitor) -> Option<String> {
    let (_, _, code) = PUSH_EXAMPLES.iter().find(|(id, _, _)| *id == language)?;
    let url = format!(
        "{}/api/push/{}?status=up&msg=OK&ping=",
        base_url.trim_end_matches('/'),
        m.push_token.as_deref().unwrap_or_default()
    );
    Some(
        code.replacen("60", &m.interval.to_string(), 1)
            .replacen(PUSH_URL_PLACEHOLDER, &url, 1),
    )
}

/// Upstream baseURL: `primaryBaseURL`, else the address the browser used (Origin, else Host).
async fn base_url(s: &AppState, headers: &axum::http::HeaderMap) -> Result<String> {
    if let Some(url) = crate::system::setting_str(&s.db, "primaryBaseURL").await? {
        return Ok(url);
    }
    let get = |n: &str| headers.get(n).and_then(|v| v.to_str().ok());
    if let Some(origin) = get("origin").filter(|o| *o != "null") {
        return Ok(origin.to_string());
    }
    Ok(format!("http://{}", get("host").unwrap_or("localhost")))
}

#[derive(Deserialize)]
struct LanguageQuery {
    language: String,
}

async fn push_example_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<LanguageQuery>,
    headers: axum::http::HeaderMap,
) -> Result<Json<serde_json::Value>> {
    // upstream: /^[a-z-]+$/
    if q.language.is_empty()
        || !q
            .language
            .chars()
            .all(|c| c.is_ascii_lowercase() || c == '-')
    {
        return Err(bad("Invalid language"));
    }
    let m = get_one(&s.db, id).await?;
    let base = base_url(&s, &headers).await?;
    let code = push_example(&q.language, &base, &m).ok_or_else(|| not_found("Not found"))?;
    Ok(Json(serde_json::json!({ "code": code })))
}

async fn push_examples_h<A: Auth>(_: A) -> Json<serde_json::Value> {
    Json(serde_json::Value::Array(
        PUSH_EXAMPLES
            .iter()
            .map(|(id, name, _)| serde_json::json!({"id": id, "name": name}))
            .collect(),
    ))
}

#[derive(Deserialize)]
struct ChartQuery {
    hours: Option<i64>,
    /// End the window this many hours ago (compare with an earlier period).
    shift: Option<i64>,
}

async fn chart_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Query(q): Query<ChartQuery>,
) -> Result<Json<Vec<ChartPoint>>> {
    ensure_exists(&s.db, id).await?;
    let hours = q.hours.unwrap_or(24);
    let shift = q.shift.unwrap_or(0);
    if !(1..=8760).contains(&hours) || !(0..=8760).contains(&shift) {
        return Err(bad("Invalid period."));
    }
    let mut points = ruptime_engine::uptime::chart_at(&s.db, id, hours, shift).await?;
    if hours + shift <= 168 {
        ruptime_engine::uptime::add_percentiles(&s.db, id, hours + shift, &mut points).await?;
    }
    Ok(Json(points))
}
