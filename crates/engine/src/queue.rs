//! Retry queue for failed notification sends: backoff from 30 s up to an hour; a send is dropped after a day.
use std::time::Duration;

use chrono::{DateTime, Utc};
use ruptime_state::AppState;
use sqlx::{PgPool, Row};

/// A failed send older than this is dropped (logged): the news is stale by then.
const GIVE_UP: chrono::Duration = chrono::Duration::hours(24);
const TICK: Duration = Duration::from_secs(30);

/// Wait before retry number `attempts` (1-based): 30 s, 2 min, 8 min, 32 min, then hourly.
pub(crate) fn backoff(attempts: i32) -> chrono::Duration {
    let exp = u32::try_from(attempts.clamp(1, 5) - 1).unwrap_or(0);
    chrono::Duration::seconds((30 * 4_i64.pow(exp)).min(3600))
}

/// Queues a failed send of `msg` for `beat` (as sent, flap notices included).
pub(crate) async fn enqueue(
    db: &PgPool,
    notification_id: i64,
    monitor_id: i64,
    beat: &ruptime_core::Heartbeat,
    msg: &str,
    err: &anyhow::Error,
) {
    let res = sqlx::query(
        "INSERT INTO notification_queue (notification_id, monitor_id, heartbeat_id, msg, last_error, next_try, heartbeat_msg, notice)
         VALUES ($1, $2, NULLIF($3, 0), $4, $5, $6, $7, $8)",
    )
    .bind(notification_id)
    .bind(monitor_id)
    .bind(beat.id)
    .bind(msg)
    .bind(crate::beat::storable(&format!("{err:#}")))
    .bind(Utc::now() + backoff(1))
    .bind(&beat.msg)
    .bind(beat.notice)
    .execute(db)
    .await;
    if let Err(e) = res {
        tracing::error!("cannot queue notification {notification_id} for retry: {e:#}");
    }
}

/// A newer send to this channel for this monitor went out: older queued ones would arrive out of order.
/// `up_to`: only rows up to this queue id (a retry that succeeded); `None` for a live send (all rows).
pub(crate) async fn superseded(
    db: &PgPool,
    notification_id: i64,
    monitor_id: i64,
    up_to: Option<i64>,
) {
    let res = sqlx::query(
        "DELETE FROM notification_queue WHERE notification_id = $1 AND monitor_id = $2 AND ($3::bigint IS NULL OR id <= $3)",
    )
    .bind(notification_id)
    .bind(monitor_id)
    .bind(up_to)
    .execute(db)
    .await;
    // shortcut: a failed delete is only logged; the retry worker reads the same database, so it
    // fails too until the database is back. Track pending invalidations if that ever proves wrong.
    if let Err(e) = res {
        tracing::warn!("cannot clear queued notifications: {e:#}");
    }
}

/// Runs forever: retries the sends whose next try is due.
pub(crate) async fn run(state: AppState) {
    loop {
        tokio::time::sleep(TICK).await;
        if let Err(e) = retry_due(&state).await {
            tracing::error!("notification queue: {e:#}");
        }
    }
}

async fn retry_due(state: &AppState) -> anyhow::Result<()> {
    let rows = sqlx::query(
        "SELECT id, notification_id, monitor_id, heartbeat_id, msg, attempts, created_at, heartbeat_msg, notice
         FROM notification_queue WHERE next_try <= now() ORDER BY id LIMIT 50",
    )
    .fetch_all(&state.db)
    .await?;
    // A channel that failed in this batch would most likely fail again: its other rows wait for their
    // next step instead of each holding up the batch for a provider timeout.
    let mut failing = std::collections::HashSet::new();
    for r in rows {
        let id: i64 = r.try_get("id")?;
        let notification_id: i64 = r.try_get("notification_id")?;
        let monitor_id: i64 = r.try_get("monitor_id")?;
        let attempts: i32 = r.try_get("attempts")?;
        let created: DateTime<Utc> = r.try_get("created_at")?;
        let delete = || {
            sqlx::query("DELETE FROM notification_queue WHERE id = $1")
                .bind(id)
                .execute(&state.db)
        };
        if Utc::now() - created > GIVE_UP {
            tracing::error!(
                "giving up on queued notification {notification_id} for monitor {monitor_id} after {attempts} tries"
            );
            delete().await?;
            continue;
        }
        if failing.contains(&notification_id) {
            sqlx::query("UPDATE notification_queue SET next_try = $2 WHERE id = $1")
                .bind(id)
                .bind(Utc::now() + backoff(attempts))
                .execute(&state.db)
                .await?;
            continue;
        }
        if crate::draining() {
            return Ok(());
        }
        // In line with the monitor's live sends; one that went out meanwhile cleared the row.
        let mut turn = crate::beat::take_turn(monitor_id);
        turn.wait().await;
        // The wait may have taken a while.
        if Utc::now() - created > GIVE_UP {
            delete().await?;
            continue;
        }
        let still_queued: Option<i64> =
            sqlx::query_scalar("SELECT id FROM notification_queue WHERE id = $1")
                .bind(id)
                .fetch_optional(&state.db)
                .await?;
        if still_queued.is_none() {
            continue;
        }
        // Unlinked channel or deleted monitor: nothing to retry.
        let channel = crate::beat::notification_list(&state.db, monitor_id)
            .await?
            .into_iter()
            .find(|n| n.id == notification_id);
        let monitor = crate::beat::load_monitor(&state.db, monitor_id).await?;
        let (Some(n), Some(monitor)) = (channel, monitor) else {
            delete().await?;
            continue;
        };
        let beat = match r.try_get::<Option<i64>, _>("heartbeat_id")? {
            Some(hb) => crate::beat::heartbeat_by_id(&state.db, hb).await?,
            None => None,
        };
        let msg: String = r.try_get("msg")?;
        let mut ctx = match &beat {
            Some(b) => crate::beat::notify_context(state, &monitor, b, msg).await,
            None => ruptime_plugin::NotifyContext {
                msg,
                monitor: Some(monitor.clone()),
                heartbeat: None,
                http: state.http.clone(),
                base_url: crate::beat::setting_string(&state.db, "primaryBaseURL").await,
                timezone: crate::server_timezone(&state.db).await,
                last_down_time: None,
                details: Default::default(),
            },
        };
        if let Some(hb) = ctx.heartbeat.as_mut() {
            if let Some(sent) = r.try_get::<Option<String>, _>("heartbeat_msg")? {
                hb.msg = sent;
            }
            hb.notice = match r.try_get::<Option<String>, _>("notice")?.as_deref() {
                Some("flapping") => Some("flapping"),
                Some("stable") => Some("stable"),
                Some("slow") => Some("slow"),
                Some("fast") => Some("fast"),
                _ => None,
            };
            if hb.msg.is_empty() {
                hb.msg = "N/A".into();
            }
        }
        match crate::notify::send(state, &n, ctx).await {
            Ok(_) => {
                tracing::info!("notification to {} sent on retry {attempts}", n.name);
                // Older queued news for this channel would now arrive after this one.
                superseded(&state.db, notification_id, monitor_id, Some(id)).await;
            }
            Err(e) => {
                failing.insert(notification_id);
                sqlx::query(
                    "UPDATE notification_queue SET attempts = attempts + 1, last_error = $2, next_try = $3 WHERE id = $1",
                )
                .bind(id)
                .bind(crate::beat::storable(&format!("{e:#}")))
                .bind(Utc::now() + backoff(attempts + 1))
                .execute(&state.db)
                .await?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn backoff_grows_then_caps() {
        let secs: Vec<i64> = (1..=7).map(|a| super::backoff(a).num_seconds()).collect();
        assert_eq!(secs, [30, 120, 480, 1920, 3600, 3600, 3600]);
    }
}
