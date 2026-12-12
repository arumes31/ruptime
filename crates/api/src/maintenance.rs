//! Maintenance windows (upstream socket-handlers/maintenance-socket-handler.js, model/maintenance.js jsonToBean).
use std::collections::HashMap;

use crate::Path;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::{Datelike, NaiveTime, Utc};
use ruptime_core::{LiveEvent, Maintenance};
use ruptime_state::{AppState, EngineCmd};
use serde_json::Value;
use sqlx::postgres::PgRow;
use sqlx::types::Json as SqlJson;
use sqlx::{PgConnection, PgPool, Row};

use crate::{Auth, Body, Result, bad, emit, engine, not_found};

pub(crate) fn routes<A: Auth>() -> Router<AppState> {
    Router::new()
        .route("/api/maintenance", get(list_h::<A>).post(create_h::<A>))
        .route(
            "/api/maintenance/{id}",
            get(get_h::<A>).put(update_h::<A>).delete(delete_h::<A>),
        )
        .route("/api/maintenance/{id}/pause", post(pause_h::<A>))
        .route("/api/maintenance/{id}/resume", post(resume_h::<A>))
}

const STRATEGIES: [&str; 6] = [
    "manual",
    "single",
    "recurring-interval",
    "recurring-weekday",
    "recurring-day-of-month",
    "cron",
];

const COLS: &str = "id, title, description, strategy, active, start_date, end_date, start_time, end_time, weekdays, \
    days_of_month, interval_day, cron, duration, timezone, created_at, notify";

fn from_row(r: &PgRow) -> sqlx::Result<Maintenance> {
    Ok(Maintenance {
        id: r.try_get("id")?,
        title: r.try_get("title")?,
        description: r.try_get("description")?,
        strategy: r.try_get("strategy")?,
        active: r.try_get("active")?,
        start_date: r.try_get("start_date")?,
        end_date: r.try_get("end_date")?,
        start_time: r.try_get("start_time")?,
        end_time: r.try_get("end_time")?,
        weekdays: r.try_get::<SqlJson<Vec<i32>>, _>("weekdays")?.0,
        days_of_month: r.try_get::<SqlJson<Vec<Value>>, _>("days_of_month")?.0,
        interval_day: r.try_get("interval_day")?,
        cron: r.try_get("cron")?,
        duration: r.try_get("duration")?,
        timezone: r.try_get("timezone")?,
        status: String::new(),
        monitor_ids: vec![],
        status_page_ids: vec![],
        created_at: r.try_get("created_at")?,
        notify: r.try_get("notify")?,
        ..Default::default()
    })
}

/// `server_tz` comes from `ruptime_engine::server_timezone` (needs the pool, not this connection).
async fn load(
    conn: &mut PgConnection,
    id: Option<i64>,
    server_tz: &str,
) -> Result<Vec<Maintenance>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM maintenance WHERE $1::bigint IS NULL OR id = $1 ORDER BY id"
    )))
    .bind(id)
    .fetch_all(&mut *conn)
    .await?;
    let mut list = rows
        .iter()
        .map(from_row)
        .collect::<sqlx::Result<Vec<_>>>()?;
    let ids: Vec<i64> = list.iter().map(|m| m.id).collect();
    let mut monitors: HashMap<i64, Vec<i64>> = HashMap::new();
    for (mid, monitor) in sqlx::query_as::<_, (i64, i64)>(
        "SELECT maintenance_id, monitor_id FROM monitor_maintenance WHERE maintenance_id = ANY($1) ORDER BY monitor_id",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?
    {
        monitors.entry(mid).or_default().push(monitor);
    }
    let mut pages: HashMap<i64, Vec<i64>> = HashMap::new();
    for (mid, page) in sqlx::query_as::<_, (i64, i64)>(
        "SELECT maintenance_id, status_page_id FROM maintenance_status_pages WHERE maintenance_id = ANY($1) \
         ORDER BY status_page_id",
    )
    .bind(&ids)
    .fetch_all(&mut *conn)
    .await?
    {
        pages.entry(mid).or_default().push(page);
    }
    let now = Utc::now();
    for m in &mut list {
        m.monitor_ids = monitors.remove(&m.id).unwrap_or_default();
        m.status_page_ids = pages.remove(&m.id).unwrap_or_default();
        ruptime_engine::maintenance::describe(m, now, server_tz);
    }
    Ok(list)
}

pub(crate) async fn list(conn: &mut PgConnection, server_tz: &str) -> Result<Vec<Maintenance>> {
    load(conn, None, server_tz).await
}

pub(crate) async fn get_one(db: &PgPool, id: i64) -> Result<Maintenance> {
    let tz = ruptime_engine::server_timezone(db).await;
    load(&mut *db.acquire().await?, Some(id), &tz)
        .await?
        .pop()
        .ok_or_else(|| not_found("Maintenance not found"))
}

fn valid_time(t: &Option<String>) -> bool {
    t.as_deref()
        .is_some_and(|t| NaiveTime::parse_from_str(t, "%H:%M").is_ok())
}

fn valid_day_of_month(v: &Value) -> bool {
    match v {
        Value::Number(n) => n.as_i64().is_some_and(|d| (1..=31).contains(&d)),
        Value::String(s) => matches!(
            s.as_str(),
            "lastDay1" | "lastDay2" | "lastDay3" | "lastDay4"
        ),
        _ => false,
    }
}

pub(crate) fn validate(m: &mut Maintenance) -> Result<()> {
    m.title = m.title.trim().to_string();
    if m.title.is_empty() {
        return Err(bad("Title is required"));
    }
    if !STRATEGIES.contains(&m.strategy.as_str()) {
        return Err(bad(format!("Invalid strategy: {}", m.strategy)));
    }
    if m.start_date.is_some_and(|d| d.year() > 9999) {
        return Err(bad("Invalid start date"));
    }
    if m.end_date.is_some_and(|d| d.year() > 9999) {
        return Err(bad("Invalid end date"));
    }
    if m.strategy == "cron" {
        let cron = m.cron.as_deref().map(str::trim).unwrap_or_default();
        cron.parse::<croner::Cron>()
            .map_err(|e| bad(format!("Invalid cron expression: {e}")))?;
        if m.duration.is_none_or(|d| d <= 0) {
            return Err(bad("Duration must be at least 1 minute"));
        }
    }
    if m.strategy.starts_with("recurring-") {
        if !valid_time(&m.start_time) || !valid_time(&m.end_time) {
            return Err(bad("Invalid time"));
        }
        if m.weekdays.iter().any(|d| !(1..=7).contains(d)) {
            return Err(bad("Invalid weekday"));
        }
        if !m.days_of_month.iter().all(valid_day_of_month) {
            return Err(bad("Invalid day of month"));
        }
        if m.strategy == "recurring-interval" && m.interval_day.is_none_or(|d| d < 1) {
            return Err(bad("Invalid interval day"));
        }
    }
    match m.timezone.as_deref() {
        None | Some("SAME_AS_SERVER") | Some("UTC") => {}
        Some(tz) if tz.parse::<chrono_tz::Tz>().is_ok() => {}
        Some(tz) => return Err(bad(format!("Invalid timezone: {tz}"))),
    }
    Ok(())
}

/// Insert or update and replace the monitor / status page links. Returns the id.
pub(crate) async fn save(conn: &mut PgConnection, m: &Maintenance, id: Option<i64>) -> Result<i64> {
    let q = match id {
        None => sqlx::query_scalar(
            "INSERT INTO maintenance (title, description, strategy, active, start_date, end_date, start_time, end_time, \
             weekdays, days_of_month, interval_day, cron, duration, timezone, notify) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15) RETURNING id",
        ),
        Some(_) => sqlx::query_scalar(
            "UPDATE maintenance SET title=$1, description=$2, strategy=$3, active=$4, start_date=$5, end_date=$6, \
             start_time=$7, end_time=$8, weekdays=$9, days_of_month=$10, interval_day=$11, cron=$12, duration=$13, \
             timezone=$14, notify=$15 WHERE id=$16 RETURNING id",
        ),
    };
    let q = q
        .bind(&m.title)
        .bind(&m.description)
        .bind(&m.strategy)
        .bind(m.active)
        .bind(m.start_date)
        .bind(m.end_date)
        .bind(&m.start_time)
        .bind(&m.end_time)
        .bind(SqlJson(&m.weekdays))
        .bind(SqlJson(&m.days_of_month))
        .bind(m.interval_day)
        .bind(m.cron.as_deref().map(str::trim))
        .bind(m.duration)
        .bind(&m.timezone)
        .bind(m.notify);
    let id: i64 = match id {
        Some(id) => q.bind(id),
        None => q,
    }
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| not_found("Maintenance not found"))?;
    // A moved window is announced again (its earlier announcement no longer holds).
    sqlx::query("DELETE FROM maintenance_notices WHERE maintenance_id = $1 AND ended_at IS NULL AND slot_start > now()")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    sqlx::query("DELETE FROM monitor_maintenance WHERE maintenance_id = $1")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    sqlx::query("INSERT INTO monitor_maintenance (maintenance_id, monitor_id) SELECT $1, unnest($2::bigint[]) ON CONFLICT DO NOTHING")
        .bind(id)
        .bind(&m.monitor_ids)
        .execute(&mut *conn)
        .await?;
    sqlx::query("DELETE FROM maintenance_status_pages WHERE maintenance_id = $1")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    sqlx::query(
        "INSERT INTO maintenance_status_pages (maintenance_id, status_page_id) SELECT $1, unnest($2::bigint[]) \
         ON CONFLICT DO NOTHING",
    )
    .bind(id)
    .bind(&m.status_page_ids)
    .execute(&mut *conn)
    .await?;
    Ok(id)
}

pub(crate) fn changed(s: &AppState) {
    engine(s, EngineCmd::MaintenanceChanged);
    emit(s, LiveEvent::MaintenanceChanged);
}

pub(crate) async fn upsert(
    s: &AppState,
    mut m: Maintenance,
    id: Option<i64>,
) -> Result<Maintenance> {
    validate(&mut m)?;
    let mut tx = s.db.begin().await?;
    let id = save(&mut tx, &m, id).await?;
    tx.commit().await?;
    changed(s);
    get_one(&s.db, id).await
}

/// Read-modify-write under a row lock, so a concurrent pause/resume or update is not overwritten
/// with stale fields. `apply` gets the current record and returns the new one.
pub(crate) async fn update_locked(
    s: &AppState,
    id: i64,
    apply: impl FnOnce(Maintenance) -> std::result::Result<Maintenance, String>,
) -> Result<Maintenance> {
    let tz = ruptime_engine::server_timezone(&s.db).await;
    let mut tx = s.db.begin().await?;
    sqlx::query("SELECT 1 FROM maintenance WHERE id = $1 FOR UPDATE")
        .bind(id)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| not_found("Maintenance not found"))?;
    let old = load(&mut tx, Some(id), &tz)
        .await?
        .pop()
        .ok_or_else(|| not_found("Maintenance not found"))?;
    let mut m = apply(old).map_err(bad)?;
    validate(&mut m)?;
    save(&mut tx, &m, Some(id)).await?;
    tx.commit().await?;
    changed(s);
    get_one(&s.db, id).await
}

pub(crate) async fn set_active(s: &AppState, id: i64, active: bool) -> Result<StatusCode> {
    let res = sqlx::query("UPDATE maintenance SET active = $2 WHERE id = $1")
        .bind(id)
        .bind(active)
        .execute(&s.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(not_found("Maintenance not found"));
    }
    changed(s);
    Ok(StatusCode::NO_CONTENT)
}

async fn list_h<A: Auth>(_: A, State(s): State<AppState>) -> Result<Json<Vec<Maintenance>>> {
    let tz = ruptime_engine::server_timezone(&s.db).await;
    Ok(Json(list(&mut *s.db.acquire().await?, &tz).await?))
}

async fn get_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<Json<Maintenance>> {
    Ok(Json(get_one(&s.db, id).await?))
}

async fn create_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Body(m): Body<Maintenance>,
) -> Result<Json<Maintenance>> {
    Ok(Json(upsert(&s, m, None).await?))
}

async fn update_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Body(m): Body<Maintenance>,
) -> Result<Json<Maintenance>> {
    Ok(Json(upsert(&s, m, Some(id)).await?))
}

pub(crate) async fn remove(s: &AppState, id: i64) -> Result<StatusCode> {
    let res = sqlx::query("DELETE FROM maintenance WHERE id = $1")
        .bind(id)
        .execute(&s.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(not_found("Maintenance not found"));
    }
    changed(s);
    Ok(StatusCode::NO_CONTENT)
}

async fn delete_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    remove(&s, id).await
}

async fn pause_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    set_active(&s, id, false).await
}

async fn resume_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    set_active(&s, id, true).await
}
