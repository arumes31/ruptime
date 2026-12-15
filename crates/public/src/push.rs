//! `GET|POST|... /api/push/{token}` (upstream api-router.js `router.all("/api/push/:pushToken")`).
//! Parses and validates the request; ruptime-engine's `process_push_with` owns status, retries, notifications and stats.
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use ruptime_core::Status;
use ruptime_engine::PushOutcome;
use ruptime_state::AppState;
use serde_json::{Value, json};

use crate::{Params, param, parse_float};

/// Fits safely in BIGINT and FLOAT(20,2) upstream (~3.17 years).
const MAX_PING_MS: f64 = 100_000_000_000.0;

pub async fn push(
    State(state): State<AppState>,
    Path(token): Path<String>,
    Query(params): Params,
) -> Response {
    match handle(&state, &token, &params).await {
        Ok(body) => Json(body).into_response(),
        Err(e) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "msg": public_message(&e) })),
        )
            .into_response(),
    }
}

/// `/api/push/` with an empty token: upstream matches it and finds no monitor.
pub async fn push_without_token() -> Response {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "ok": false, "msg": "Monitor not found or not active." })),
    )
        .into_response()
}

/// An error whose message upstream shows to the pusher; anything else is internal.
#[derive(Debug)]
struct Expected(String);

impl std::fmt::Display for Expected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Expected {}

/// Upstream's message for expected failures; internal errors are logged and stay generic.
fn public_message(e: &anyhow::Error) -> String {
    match e.downcast_ref::<Expected>() {
        Some(x) => x.0.clone(),
        None => {
            tracing::error!("push failed: {e:#}");
            crate::INTERNAL_ERROR.into()
        }
    }
}

async fn handle(
    state: &AppState,
    token: &str,
    params: &[(String, String)],
) -> anyhow::Result<Value> {
    let msg = param(params, "msg")
        .filter(|m| !m.is_empty())
        .unwrap_or("OK");
    // `parseFloat(ping) || null`: 0 and NaN mean "no ping".
    let ping = param(params, "ping")
        .and_then(parse_float)
        .filter(|p| *p != 0.0);
    let status_param = param(params, "status")
        .filter(|s| !s.is_empty())
        .unwrap_or("up");
    let status = if status_param == "up" {
        Status::Up
    } else {
        Status::Down
    };

    if ping.is_some_and(|p| !(0.0..=MAX_PING_MS).contains(&p)) {
        return Err(Expected(format!(
            "Invalid ping value. Must be between 0 and {MAX_PING_MS} ms."
        ))
        .into());
    }

    let monitor_id: i64 = sqlx::query_scalar(
        "SELECT id FROM monitors WHERE push_token = $1 AND active AND type = 'push'",
    )
    .bind(token)
    .fetch_optional(&state.db)
    .await?
    .ok_or_else(|| Expected("Monitor not found or not active.".into()))?;

    // Serialize pushes per monitor so concurrent results see each other's beats (retries, down_count).
    let lock = monitor_lock(monitor_id);
    let _guard = lock.lock().await;
    Ok(
        match ruptime_engine::process_push_with(
            state,
            monitor_id,
            status,
            // upstream: only an explicit `status=down` skips the retries.
            param(params, "status") == Some("down"),
            msg.chars().take(1000).collect(), // bounded: the text goes into storage and alerts
            ping,
        )
        .await?
        {
            PushOutcome::Stored(_) => json!({ "ok": true }),
            PushOutcome::NotSaved => json!({ "ok": true, "msg": "ping was not saved" }),
        },
    )
}

/// One async mutex per pushed monitor (bounded by the number of push monitors).
fn monitor_lock(monitor_id: i64) -> Arc<tokio::sync::Mutex<()>> {
    static LOCKS: LazyLock<Mutex<HashMap<i64, Arc<tokio::sync::Mutex<()>>>>> =
        LazyLock::new(Default::default);
    let mut locks = LOCKS.lock().unwrap_or_else(PoisonError::into_inner);
    locks.entry(monitor_id).or_default().clone()
}
