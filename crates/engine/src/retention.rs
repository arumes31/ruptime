//! Data retention job (upstream server/jobs/clear-old-data.js, cron "14 03 * * *" in server time).
use std::time::Duration;

use chrono::Utc;
use ruptime_state::AppState;
use serde_json::Value;
use sqlx::PgPool;

/// Upstream DEFAULT_KEEP_PERIOD.
const DEFAULT_KEEP_PERIOD: i64 = 365;

pub(crate) async fn run(state: AppState) {
    loop {
        let tz = crate::server_tz(&state.db).await;
        let wait = crate::next_run("14 03 * * *", tz).unwrap_or(Duration::from_secs(24 * 3600));
        tokio::time::sleep(wait).await;
        if let Err(e) = clear_old_data(&state.db).await {
            tracing::error!("clearOldData: Failed to clear old data: {e:#}");
        }
    }
}

/// Upstream `Database.clearHeartbeatData`: drop non-important beats older than 24h, keeping the last 100 per monitor.
/// One monitor per statement, so a large table is never ranked and deleted in one long transaction.
async fn clear_heartbeat_data(db: &PgPool) -> anyhow::Result<()> {
    let ids: Vec<i64> = sqlx::query_scalar("SELECT DISTINCT monitor_id FROM heartbeats")
        .fetch_all(db)
        .await?;
    for id in ids {
        sqlx::query(
            "DELETE FROM heartbeats WHERE monitor_id = $1 AND NOT important
               AND time < now() - interval '24 hours'
               AND id NOT IN (SELECT id FROM heartbeats WHERE monitor_id = $1 ORDER BY time DESC LIMIT 100)",
        )
        .bind(id)
        .execute(db)
        .await?;
    }
    Ok(())
}

/// The audit log is kept a year, whatever keepDataPeriodDays says.
async fn clear_audit_log(db: &PgPool) -> anyhow::Result<()> {
    sqlx::query("DELETE FROM audit_log WHERE time < now() - interval '365 days'")
        .execute(db)
        .await?;
    Ok(())
}

/// Upper bound of `keepDataPeriodDays` used here (100 years), so the interval math cannot overflow.
const MAX_KEEP_PERIOD: i64 = 36500;

/// Read `keepDataPeriodDays` (stored as the default when missing).
async fn keep_period(db: &PgPool) -> anyhow::Result<i64> {
    let setting = ruptime_state::get_setting(db, "keepDataPeriodDays").await?;
    let period = match setting.as_ref() {
        Some(Value::Number(n)) => n.as_f64().map(|f| f as i64),
        // parseInt semantics: leading integer of the string.
        Some(Value::String(s)) => {
            let digits: String = s
                .trim()
                .chars()
                .enumerate()
                .take_while(|(i, c)| c.is_ascii_digit() || (*i == 0 && *c == '-'))
                .map(|(_, c)| c)
                .collect();
            digits.parse().ok()
        }
        _ => None,
    };
    Ok(match period {
        Some(p) => p,
        None => {
            ruptime_state::set_setting(db, "keepDataPeriodDays", &Value::from(DEFAULT_KEEP_PERIOD))
                .await?;
            DEFAULT_KEEP_PERIOD
        }
    })
}

/// Delete heartbeats and daily stats older than `period` days.
async fn clear_by_period(db: &PgPool, period: i64) -> anyhow::Result<()> {
    let period = period.min(MAX_KEEP_PERIOD);
    // batches keep each transaction (and its locks and WAL) small
    while sqlx::query(
        "DELETE FROM heartbeats WHERE id IN (SELECT id FROM heartbeats
           WHERE time < now() - make_interval(days => $1) LIMIT 10000)",
    )
    .bind(i32::try_from(period)?)
    .execute(db)
    .await?
    .rows_affected()
        > 0
    {}
    let cutoff = crate::uptime::Period::Day.key(Utc::now() - chrono::Duration::days(period));
    sqlx::query("DELETE FROM stat_daily WHERE timestamp < $1")
        .bind(cutoff)
        .execute(db)
        .await?;
    Ok(())
}

/// Upstream prunes these per monitor on its next beat; also clear them for paused monitors.
async fn clear_fine_stats(db: &PgPool) -> anyhow::Result<()> {
    let now = Utc::now();
    let minute_cut = crate::uptime::Period::Minute.key(now - chrono::Duration::hours(24));
    let hour_cut = crate::uptime::Period::Hour.key(now - chrono::Duration::days(30));
    sqlx::query("DELETE FROM stat_minutely WHERE timestamp < $1")
        .bind(minute_cut)
        .execute(db)
        .await?;
    sqlx::query("DELETE FROM stat_hourly WHERE timestamp < $1")
        .bind(hour_cut)
        .execute(db)
        .await?;
    Ok(())
}

/// One run of the job (also used by tests). A failing step is logged and the others still run;
/// the first error is returned at the end.
pub async fn clear_old_data(db: &PgPool) -> anyhow::Result<()> {
    let mut first_err = None;
    let mut step = |name: &str, r: anyhow::Result<()>| {
        if let Err(e) = r {
            tracing::error!("clearOldData: {name} failed: {e:#}");
            first_err.get_or_insert(e);
        }
    };
    step("heartbeat cleanup", clear_heartbeat_data(db).await);
    match keep_period(db).await {
        Ok(period) if period < 1 => tracing::info!(
            "clearOldData: Data deletion has been disabled as period is less than 1. Period is {period} days."
        ),
        Ok(period) => step("period cleanup", clear_by_period(db, period).await),
        Err(e) => step("reading keepDataPeriodDays", Err(e)),
    }
    step("stat cleanup", clear_fine_stats(db).await);
    step("audit log cleanup", clear_audit_log(db).await);
    first_err.map_or(Ok(()), Err)
}
