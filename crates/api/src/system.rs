//! /api/ws live events, server info, plugin catalogues and database maintenance.
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use std::time::Duration;

use axum::http::{HeaderMap, StatusCode};
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use ruptime_core::{LiveEvent, MonitorTypeInfo, ProviderInfo, ServerInfo};
use ruptime_state::AppState;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::sync::broadcast::error::RecvError;

use crate::{Auth, Body, Error, Msg, Result, bad};

pub(crate) fn routes<A: Auth>() -> Router<AppState> {
    Router::new()
        .route("/api/ws", get(ws_h::<A>))
        .route("/api/server-info", get(server_info_h::<A>))
        .route("/api/monitor-types", get(monitor_types_h::<A>))
        .route("/api/notification-providers", get(providers_h::<A>))
        .route("/api/database/size", get(db_size_h::<A>))
        .route("/api/database/shrink", post(db_shrink_h::<A>))
        .route("/api/webpush/vapid-public-key", get(vapid_h::<A>))
        .route("/api/pm2-processes", get(pm2_h::<A>))
        .route("/api/apprise", get(apprise_h::<A>))
        .route("/api/chrome/test", post(chrome_test_h::<A>))
        .route("/api/server-timezone/init", post(timezone_init_h::<A>))
        .route("/api/engine/health", get(engine_health_h::<A>))
}

/// Engine health for the header: checks stored in the last minute, their average database write time,
/// whether a monitor loop is stuck, and failed notifications waiting for a retry.
async fn engine_health_h<A: Auth>(_: A, State(s): State<AppState>) -> Result<Json<Value>> {
    let (checks, store_ms) = ruptime_engine::stats::last_minute();
    let queue: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM notification_queue")
        .fetch_one(&s.db)
        .await
        .map_err(anyhow::Error::from)?;
    Ok(Json(json!({
        "checksPerMinute": checks,
        "storeMs": store_ms,
        "stalled": ruptime_engine::is_stalled(ruptime_engine::seconds_overdue()),
        "notificationQueue": queue,
    })))
}

async fn ws_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Result<Response> {
    let bypass = std::env::var("RUPTIME_WS_ORIGIN_CHECK").is_ok_and(|v| v == "bypass");
    if !bypass {
        let trust_proxy = ruptime_state::get_setting(&s.db, "trustProxy")
            .await?
            .is_some_and(|v| v.as_bool() == Some(true));
        if !origin_allowed(&headers, trust_proxy) {
            tracing::error!(
                "WebSocket origin {:?} does not match host {:?}",
                headers.get("origin"),
                headers.get("host")
            );
            return Err(Error::Forbidden("Origin not allowed".into()));
        }
    }
    Ok(ws.on_upgrade(move |socket| forward_events::<A>(s, headers, socket)))
}

/// Upstream uptime-kuma-server.ts allowRequest: no Origin (not a browser) passes; otherwise the Origin's
/// host[:port] must equal Host, or X-Forwarded-Host behind a trusted proxy (upstream compares
/// X-Forwarded-For there, which can never hold a host; deliberate fix).
pub(crate) fn origin_allowed(headers: &HeaderMap, trust_proxy: bool) -> bool {
    let get = |n: &str| headers.get(n).map(|v| v.to_str().unwrap_or_default());
    let Some(origin) = get("origin") else {
        return true;
    };
    let Some(origin_host) = origin
        .split_once("://")
        .map(|(_, rest)| rest.split(['/', '?', '#']).next().unwrap_or_default())
        .filter(|h| !h.is_empty())
    else {
        return false;
    };
    let same = |h: Option<&str>| h.is_some_and(|h| h.trim().eq_ignore_ascii_case(origin_host));
    same(get("host"))
        || (trust_proxy && same(get("x-forwarded-host").and_then(|h| h.split(',').next())))
}

/// How often an open socket re-checks that its session still exists.
const SESSION_RECHECK: Duration = Duration::from_secs(30);

/// Re-run the auth extractor on the headers of the upgrade request (session cookie / auth-disabled setting).
async fn session_valid<A: Auth>(s: &AppState, headers: &HeaderMap) -> bool {
    let (mut parts, ()) = axum::http::Request::new(()).into_parts();
    parts.headers = headers.clone();
    A::from_request_parts(&mut parts, s).await.is_ok()
}

/// Forward every LiveEvent as a JSON text frame until either side closes; lagged events are skipped.
/// `LoggedOut` is never forwarded (it would log out every client); it only triggers an immediate session
/// re-check, besides the periodic one, and the socket closes once its session is gone.
async fn forward_events<A: Auth>(s: AppState, headers: HeaderMap, mut socket: WebSocket) {
    let mut rx = s.events.subscribe();
    let mut recheck = tokio::time::interval_at(
        tokio::time::Instant::now() + SESSION_RECHECK,
        SESSION_RECHECK,
    );
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
                Ok(LiveEvent::LoggedOut) => {
                    if !session_valid::<A>(&s, &headers).await {
                        break;
                    }
                }
                Ok(ev) => {
                    let text = match serde_json::to_string(&ev) {
                        Ok(t) => t,
                        Err(e) => {
                            tracing::warn!("live event serialization failed: {e}");
                            continue;
                        }
                    };
                    if socket.send(Message::Text(text.into())).await.is_err() {
                        break;
                    }
                }
                // Skipped events leave the client stale: close, so it reconnects and reloads its snapshot.
                Err(RecvError::Lagged(n)) => {
                    tracing::debug!("ws client lagged, skipped {n} events; closing");
                    break;
                }
                Err(RecvError::Closed) => break,
            },
            _ = recheck.tick() => {
                if !session_valid::<A>(&s, &headers).await {
                    break;
                }
            }
            msg = socket.recv() => match msg {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
        }
    }
    let _ = socket.send(Message::Close(None)).await;
}

/// String setting, `None` when missing or empty.
pub(crate) async fn setting_str(db: &PgPool, key: &str) -> Result<Option<String>> {
    Ok(ruptime_state::get_setting(db, key)
        .await?
        .and_then(|v| v.as_str().map(str::to_string))
        .filter(|v| !v.is_empty()))
}

pub(crate) async fn server_info(s: &AppState) -> Result<ServerInfo> {
    Ok(ServerInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        latest_version: ruptime_auth::update_check::latest_version(),
        server_timezone: ruptime_engine::server_timezone(&s.db).await,
        server_time: Some(Utc::now()),
        primary_base_url: setting_str(&s.db, "primaryBaseURL").await?,
        is_container: std::path::Path::new("/.dockerenv").exists()
            || std::env::var_os("RUPTIME_CONTAINER").is_some(),
    })
}

async fn server_info_h<A: Auth>(_: A, State(s): State<AppState>) -> Result<Json<ServerInfo>> {
    Ok(Json(server_info(&s).await?))
}

async fn monitor_types_h<A: Auth>(_: A, State(s): State<AppState>) -> Json<Vec<MonitorTypeInfo>> {
    Json(s.monitors.iter().map(|t| t.info()).collect())
}

async fn providers_h<A: Auth>(_: A, State(s): State<AppState>) -> Json<Vec<ProviderInfo>> {
    Json(s.notifiers.iter().map(|p| p.info()).collect())
}

async fn db_size_h<A: Auth>(_: A, State(s): State<AppState>) -> Result<Json<Value>> {
    let bytes: i64 = sqlx::query_scalar("SELECT pg_database_size(current_database())")
        .fetch_one(&s.db)
        .await?;
    Ok(Json(json!({ "bytes": bytes })))
}

/// Upstream runs SQLite VACUUM; plain VACUUM keeps tables writable while the engine runs.
async fn db_shrink_h<A: Auth>(_: A, State(s): State<AppState>) -> Result<StatusCode> {
    sqlx::query("VACUUM (ANALYZE)").execute(&s.db).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Upstream getWebpushVapidPublicKey: generate and store the key pair on first use.
async fn vapid_h<A: Auth>(_: A, State(s): State<AppState>) -> Result<Json<Value>> {
    if let Some(key) = setting_str(&s.db, "webpushPublicVapidKey").await? {
        return Ok(Json(json!({ "key": key })));
    }
    let (public, private) = ruptime_notify_b::webpush::generate_vapid_keys();
    let mut tx = s.db.begin().await?;
    // Two first requests at once: the first insert wins, the other reads it back.
    for (key, value) in [
        ("webpushPublicVapidKey", &public),
        ("webpushPrivateVapidKey", &private),
    ] {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES ($1, $2) ON CONFLICT (key) DO NOTHING",
        )
        .bind(key)
        .bind(Value::String(value.clone()))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    let key = setting_str(&s.db, "webpushPublicVapidKey")
        .await?
        .unwrap_or(public);
    Ok(Json(json!({ "key": key })))
}

async fn pm2_h<A: Auth>(_: A) -> Result<Json<Vec<String>>> {
    Ok(Json(
        ruptime_monitors_svc::pm2::process_list()
            .await
            .map_err(|e| bad(format!("{e:#}")))?,
    ))
}

/// Upstream checkApprise: whether the `apprise` CLI can be run.
async fn apprise_h<A: Auth>(_: A) -> Json<Value> {
    let installed = tokio::process::Command::new("apprise")
        .arg("--version")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .status();
    let installed = tokio::time::timeout(Duration::from_secs(10), installed)
        .await
        .is_ok_and(|r| r.is_ok_and(|s| s.success()));
    Json(json!({ "installed": installed }))
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct ChromeTest {
    executable: String,
}

async fn chrome_test_h<A: Auth>(_: A, Body(b): Body<ChromeTest>) -> Result<Json<Msg>> {
    let msg = ruptime_monitors_svc::real_browser::test_chrome(b.executable.trim())
        .await
        .map_err(|e| bad(format!("{e:#}")))?;
    Ok(Json(Msg { msg }))
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct TimezoneInit {
    timezone: String,
}

/// Upstream initServerTimezone (once, on the first login): adopt the browser's zone unless one is set.
pub(crate) async fn init_timezone(db: &PgPool, tz: &str) -> Result<()> {
    let tz = tz.trim();
    if tz.parse::<chrono_tz::Tz>().is_err() {
        return Err(bad("Invalid timezone"));
    }
    let mut tx = db.begin().await?;
    // Claims the one-time flag atomically; a second call finds it set and changes nothing.
    let first = sqlx::query(
        "INSERT INTO settings (key, value) VALUES ('initServerTimezone', 'true') ON CONFLICT (key) DO NOTHING",
    )
    .execute(&mut *tx)
    .await?
    .rows_affected()
        == 1;
    if first {
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES ('serverTimezone', $1) ON CONFLICT (key) DO UPDATE \
             SET value = EXCLUDED.value WHERE settings.value IS NULL OR settings.value #>> '{}' IS NULL \
             OR settings.value #>> '{}' = ''",
        )
        .bind(Value::String(tz.to_string()))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(())
}

async fn timezone_init_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Body(b): Body<TimezoneInit>,
) -> Result<StatusCode> {
    init_timezone(&s.db, &b.timezone).await?;
    Ok(StatusCode::NO_CONTENT)
}
