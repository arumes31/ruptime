//! `GET|POST|... /api/push/{token}` (upstream api-router.js `router.all("/api/push/:pushToken")`).
use anyhow::{Context, bail};
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use chrono::Utc;
use kuma_core::{Heartbeat, LiveEvent, Status};
use kuma_state::AppState;
use serde_json::json;
use sqlx::Row;

use crate::{Params, latest_heartbeat, param, parse_float};

/// Fits safely in BIGINT and FLOAT(20,2) upstream (~3.17 years).
const MAX_PING_MS: f64 = 100_000_000_000.0;

pub async fn push(
    State(state): State<AppState>,
    Path(token): Path<String>,
    Query(params): Params,
) -> Response {
    match handle(&state, &token, &params).await {
        Ok(()) => Json(json!({ "ok": true })).into_response(),
        Err(e) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "ok": false, "msg": e.to_string() })),
        )
            .into_response(),
    }
}

async fn handle(state: &AppState, token: &str, params: &[(String, String)]) -> anyhow::Result<()> {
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
    let reported = if status_param == "up" {
        Status::Up
    } else {
        Status::Down
    };
    // Only an explicit status=down bypasses the retries.
    let explicit_down = param(params, "status") == Some("down");

    if ping.is_some_and(|p| !(0.0..=MAX_PING_MS).contains(&p)) {
        bail!("Invalid ping value. Must be between 0 and {MAX_PING_MS} ms.");
    }

    let monitor = sqlx::query(
        "SELECT id, max_retries, resend_interval, upside_down FROM monitors
         WHERE push_token = $1 AND active AND type = 'push'",
    )
    .bind(token)
    .fetch_optional(&state.db)
    .await?
    .context("Monitor not found or not active.")?;
    let monitor_id: i64 = monitor.try_get("id")?;
    let max_retries: i32 = monitor.try_get("max_retries")?;
    let resend_interval: i32 = monitor.try_get("resend_interval")?;
    let upside_down: bool = monitor.try_get("upside_down")?;

    let previous = latest_heartbeat(&state.db, monitor_id).await?;
    let (status, retries) =
        if kuma_engine::maintenance::is_under_maintenance(&state.db, monitor_id).await? {
            // Upstream sets a "Monitor under maintenance" local but stores the pushed msg; kept as is.
            (Status::Maintenance, 0)
        } else {
            determine_status(
                reported,
                previous.as_ref(),
                max_retries,
                upside_down,
                explicit_down,
            )
        };
    record_push_beat(
        state,
        monitor_id,
        resend_interval,
        previous,
        status,
        retries,
        msg,
        ping,
    )
    .await
}

/// upstream `determineStatus`: returns (status, retries).
fn determine_status(
    reported: Status,
    previous: Option<&Heartbeat>,
    max_retries: i32,
    upside_down: bool,
    explicit_down: bool,
) -> (Status, i32) {
    let status = match (upside_down, reported) {
        (true, Status::Up) => Status::Down,
        (true, Status::Down) => Status::Up,
        (_, s) => s,
    };
    if explicit_down && status == Status::Down {
        return (Status::Down, 0);
    }
    let Some(prev) = previous else {
        return if status == Status::Down && max_retries > 0 {
            (Status::Pending, 1)
        } else {
            (status, 0)
        };
    };
    match (prev.status, status) {
        (Status::Up, Status::Down) if max_retries > 0 && prev.retries < max_retries => {
            (Status::Pending, prev.retries + 1)
        }
        (Status::Up, Status::Down) => (Status::Down, 0),
        (Status::Pending, Status::Down) if prev.retries < max_retries => {
            (Status::Pending, prev.retries + 1)
        }
        (_, Status::Down) => (Status::Down, prev.retries + 1),
        (_, s) => (s, 0),
    }
}

/// upstream `Monitor.isImportantBeat`.
fn is_important_beat(first: bool, prev: Option<Status>, cur: Status) -> bool {
    use Status::*;
    first
        || matches!(
            (prev, cur),
            (Some(Down), Maintenance)
                | (Some(Up), Maintenance)
                | (Some(Maintenance), Down)
                | (Some(Maintenance), Up)
                | (Some(Up), Down)
                | (Some(Down), Up)
                | (Some(Pending), Down)
        )
}

/// upstream `Monitor.isImportantForNotification`.
fn is_important_for_notification(first: bool, prev: Option<Status>, cur: Status) -> bool {
    use Status::*;
    first
        || matches!(
            (prev, cur),
            (Some(Maintenance), Down) | (Some(Up), Down) | (Some(Down), Up) | (Some(Pending), Down)
        )
}

/// TEMPORARY passive-result handling until kuma-engine exposes `process_push` (contract request in the
/// public agent's report). Stores the beat with upstream's important / down_count semantics and broadcasts it.
/// Engine-owned parts not done here: sending notifications, uptime stats (stat_* tables), Prometheus state and
/// the "ping was not saved" skip for a second push inside the same interval window.
#[expect(
    clippy::too_many_arguments,
    reason = "temporary bridge, replaced by kuma_engine::process_push"
)]
async fn record_push_beat(
    state: &AppState,
    monitor_id: i64,
    resend_interval: i32,
    previous: Option<Heartbeat>,
    status: Status,
    retries: i32,
    msg: &str,
    ping: Option<f64>,
) -> anyhow::Result<()> {
    let now = Utc::now();
    let first = previous.is_none();
    let prev_status = previous.as_ref().map(|p| p.status);
    let mut down_count = previous.as_ref().map_or(0, |p| p.down_count);
    let important = is_important_beat(first, prev_status, status);
    if is_important_for_notification(first, prev_status, status) {
        down_count = 0;
        // STUB: send notifications (engine-owned, see process_push request).
    } else if status == Status::Down && resend_interval > 0 {
        down_count += 1;
        if down_count >= resend_interval {
            // STUB: resend the DOWN notification (engine-owned).
            down_count = 0;
        }
    }
    let duration = previous.as_ref().map_or(0, |p| {
        i32::try_from((now - p.time).num_seconds()).unwrap_or(i32::MAX)
    });

    let mut beat = Heartbeat {
        id: 0,
        monitor_id,
        status,
        msg: msg.to_string(),
        time: now,
        ping,
        duration,
        important,
        retries,
        down_count,
    };
    beat.id = sqlx::query_scalar(
        "INSERT INTO heartbeats (monitor_id, status, msg, time, ping, duration, important, retries, down_count)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id",
    )
    .bind(monitor_id)
    .bind(i16::from(status))
    .bind(&beat.msg)
    .bind(now)
    .bind(ping)
    .bind(duration)
    .bind(important)
    .bind(retries)
    .bind(down_count)
    .fetch_one(&state.db)
    .await?;
    // No receivers (nobody connected) is not an error.
    let _ = state.events.send(LiveEvent::Heartbeat(beat));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beat(status: Status, retries: i32) -> Heartbeat {
        Heartbeat {
            status,
            retries,
            ..Default::default()
        }
    }

    #[test]
    fn first_beat() {
        assert_eq!(
            determine_status(Status::Up, None, 3, false, false),
            (Status::Up, 0)
        );
        assert_eq!(
            determine_status(Status::Down, None, 3, false, false),
            (Status::Pending, 1)
        );
        assert_eq!(
            determine_status(Status::Down, None, 0, false, false),
            (Status::Down, 0)
        );
        assert_eq!(
            determine_status(Status::Down, None, 3, false, true),
            (Status::Down, 0)
        );
    }

    #[test]
    fn retries_then_down() {
        let up = beat(Status::Up, 0);
        assert_eq!(
            determine_status(Status::Down, Some(&up), 2, false, false),
            (Status::Pending, 1)
        );
        let pending = beat(Status::Pending, 1);
        assert_eq!(
            determine_status(Status::Down, Some(&pending), 2, false, false),
            (Status::Pending, 2)
        );
        let pending = beat(Status::Pending, 2);
        assert_eq!(
            determine_status(Status::Down, Some(&pending), 2, false, false),
            (Status::Down, 3)
        );
        let down = beat(Status::Down, 3);
        assert_eq!(
            determine_status(Status::Up, Some(&down), 2, false, false),
            (Status::Up, 0)
        );
        assert_eq!(
            determine_status(Status::Down, Some(&up), 0, false, false),
            (Status::Down, 0)
        );
    }

    #[test]
    fn upside_down_flips() {
        assert_eq!(
            determine_status(Status::Up, None, 0, true, false),
            (Status::Down, 0)
        );
        // An explicit down that flips to UP is a normal UP.
        assert_eq!(
            determine_status(Status::Down, None, 0, true, true),
            (Status::Up, 0)
        );
    }

    #[test]
    fn importance() {
        assert!(is_important_beat(true, None, Status::Up));
        assert!(!is_important_beat(false, Some(Status::Up), Status::Pending));
        assert!(is_important_beat(
            false,
            Some(Status::Up),
            Status::Maintenance
        ));
        assert!(!is_important_for_notification(
            false,
            Some(Status::Up),
            Status::Maintenance
        ));
        assert!(is_important_for_notification(
            false,
            Some(Status::Pending),
            Status::Down
        ));
    }
}
