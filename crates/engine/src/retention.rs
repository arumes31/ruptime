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
        let tz = crate::maintenance::server_timezone(&state.db)
            .await
            .unwrap_or(chrono_tz::Tz::UTC);
        let wait = crate::next_run("14 03 * * *", tz).unwrap_or(Duration::from_secs(24 * 3600));
        tokio::time::sleep(wait).await;
        if let Err(e) = clear_old_data(&state.db).await {
            tracing::error!("clearOldData: Failed to clear old data: {e:#}");
        }
    }
}

/// Upstream `Database.clearHeartbeatData`: drop non-important beats older than 24h, keeping the last 100 per monitor.
async fn clear_heartbeat_data(db: &PgPool) -> anyhow::Result<()> {
    sqlx::query(
        "DELETE FROM heartbeats h WHERE NOT h.important AND h.time < now() - interval '24 hours'
         AND h.id NOT IN (SELECT id FROM (SELECT id, row_number() OVER (PARTITION BY monitor_id ORDER BY time DESC) AS rn FROM heartbeats) r WHERE r.rn <= 100)",
    )
    .execute(db)
    .await?;
    Ok(())
}

/// One run of the job (also used by tests).
pub async fn clear_old_data(db: &PgPool) -> anyhow::Result<()> {
    clear_heartbeat_data(db).await?;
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
    let period = match period {
        Some(p) => p,
        None => {
            ruptime_state::set_setting(db, "keepDataPeriodDays", &Value::from(DEFAULT_KEEP_PERIOD))
                .await?;
            DEFAULT_KEEP_PERIOD
        }
    };
    if period < 1 {
        tracing::info!(
            "clearOldData: Data deletion has been disabled as period is less than 1. Period is {period} days."
        );
        return Ok(());
    }
    sqlx::query("DELETE FROM heartbeats WHERE time < now() - make_interval(hours => $1)")
        .bind(i32::try_from(period * 24)?)
        .execute(db)
        .await?;
    let cutoff = crate::uptime::Period::Day.key(Utc::now() - chrono::Duration::days(period));
    sqlx::query("DELETE FROM stat_daily WHERE timestamp < $1")
        .bind(cutoff)
        .execute(db)
        .await?;
    // Upstream prunes these per monitor on its next beat; also clear them for paused monitors.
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
