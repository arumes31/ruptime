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

use crate::{Auth, Result};

pub(crate) fn routes<A: Auth>() -> Router<AppState> {
    Router::new()
        .route("/api/ws", get(ws_h::<A>))
        .route("/api/server-info", get(server_info_h::<A>))
        .route("/api/monitor-types", get(monitor_types_h::<A>))
        .route("/api/notification-providers", get(providers_h::<A>))
        .route("/api/database/size", get(db_size_h::<A>))
        .route("/api/database/shrink", post(db_shrink_h::<A>))
        .route("/api/webpush/vapid-public-key", get(vapid_h::<A>))
}

async fn ws_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    ws.on_upgrade(move |socket| forward_events::<A>(s, headers, socket))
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
                Err(RecvError::Lagged(n)) => tracing::debug!("ws client lagged, skipped {n} events"),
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

/// Upstream getTimezone: `serverTimezone` setting, then TZ, then the system zone, then UTC.
pub(crate) async fn server_timezone(db: &PgPool) -> Result<String> {
    if let Some(tz) = setting_str(db, "serverTimezone").await? {
        return Ok(tz);
    }
    Ok(std::env::var("TZ")
        .ok()
        .filter(|tz| !tz.is_empty())
        .or_else(|| iana_time_zone::get_timezone().ok())
        .unwrap_or_else(|| "UTC".into()))
}

pub(crate) async fn server_info(s: &AppState) -> Result<ServerInfo> {
    Ok(ServerInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        latest_version: None,
        server_timezone: server_timezone(&s.db).await?,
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
