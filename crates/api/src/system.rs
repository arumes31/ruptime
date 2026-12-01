//! /api/ws live events, server info, plugin catalogues and database maintenance.
use axum::extract::State;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use chrono::Utc;
use kuma_core::{MonitorTypeInfo, ProviderInfo, ServerInfo};
use kuma_state::AppState;
use serde_json::{Value, json};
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
}

async fn ws_h<A: Auth>(_: A, State(s): State<AppState>, ws: WebSocketUpgrade) -> Response {
    ws.on_upgrade(move |socket| forward_events(s, socket))
}

/// Forward every LiveEvent as a JSON text frame until either side closes; lagged events are skipped.
async fn forward_events(s: AppState, mut socket: WebSocket) {
    let mut rx = s.events.subscribe();
    loop {
        tokio::select! {
            ev = rx.recv() => match ev {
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
            msg = socket.recv() => match msg {
                Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                Some(Ok(_)) => {}
            },
        }
    }
}

fn server_timezone() -> String {
    std::env::var("TZ")
        .ok()
        .filter(|tz| !tz.is_empty())
        .or_else(|| iana_time_zone::get_timezone().ok())
        .unwrap_or_else(|| "UTC".into())
}

pub(crate) async fn server_info(s: &AppState) -> Result<ServerInfo> {
    let primary_base_url = kuma_state::get_setting(&s.db, "primaryBaseURL")
        .await?
        .and_then(|v| v.as_str().map(str::to_string))
        .filter(|v| !v.is_empty());
    Ok(ServerInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        latest_version: None,
        server_timezone: server_timezone(),
        server_time: Some(Utc::now()),
        primary_base_url,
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
