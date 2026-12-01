//! Maintenance status (upstream server/model/maintenance.js).
//! Upstream keeps the status in timers; here it is computed from `now`: a cron/recurring window
//! is running when the latest start at or before `now` is less than `duration` ago.
use std::str::FromStr;

use chrono::{DateTime, Duration, NaiveTime, Utc};
use chrono_tz::Tz;
use croner::Cron;
use ruptime_core::Maintenance;
use serde_json::Value;
use sqlx::{PgPool, Row};

/// Server timezone without database access: `TZ` env, else UTC (upstream `getTimezone` order).
fn env_timezone() -> Tz {
    std::env::var("TZ")
        .ok()
        .and_then(|tz| tz.parse().ok())
        .unwrap_or(Tz::UTC)
}

/// Server timezone: `TZ` env, then the `serverTimezone` setting, else UTC.
pub(crate) async fn server_timezone(db: &PgPool) -> anyhow::Result<Tz> {
    if let Some(tz) = std::env::var("TZ").ok().and_then(|tz| tz.parse().ok()) {
        return Ok(tz);
    }
    let setting = ruptime_state::get_setting(db, "serverTimezone").await?;
    Ok(setting
        .as_ref()
        .and_then(Value::as_str)
        .and_then(|s| s.parse().ok())
        .unwrap_or(Tz::UTC))
}

/// Upstream `getTimezone`: the maintenance timezone unless empty or SAME_AS_SERVER.
fn timezone(m: &Maintenance, server: Tz) -> Tz {
    match m.timezone.as_deref() {
        None | Some("") | Some("SAME_AS_SERVER") => server,
        Some(tz) => tz.parse().unwrap_or(server),
    }
}

/// Upstream `calcDuration`: end_time - start_time, +24h across midnight. Seconds.
fn calc_duration(start: &str, end: &str) -> Option<i64> {
    let parse = |s: &str| NaiveTime::parse_from_str(s, "%H:%M").ok();
    let mut d = (parse(end)? - parse(start)?).num_seconds();
    if d < 0 {
        d += 24 * 3600;
    }
    Some(d)
}

fn hour_minute(start_time: &str) -> Option<(u32, u32)> {
    let (h, m) = start_time.split_once(':')?;
    Some((
        h.trim().parse().ok()?,
        m.trim().get(..2).unwrap_or(m.trim()).parse().ok()?,
    ))
}

/// Upstream `generateCron` + duration: (cron pattern, duration seconds).
fn schedule(m: &Maintenance) -> Option<(String, i64)> {
    if m.strategy == "cron" {
        return Some((m.cron.clone()?, i64::from(m.duration?) * 60));
    }
    let start = m.start_time.as_deref()?;
    let (hour, minute) = hour_minute(start)?;
    let duration = calc_duration(start, m.end_time.as_deref()?)?;
    let cron = match m.strategy.as_str() {
        "recurring-interval" => format!("{minute} {hour}  * * *"),
        "recurring-weekday" => {
            let mut days = m.weekdays.clone();
            days.sort_unstable();
            let list: Vec<String> = days.iter().map(i32::to_string).collect();
            format!("{minute} {hour} * * {}", list.join(","))
        }
        "recurring-day-of-month" => {
            let mut list: Vec<String> = Vec::new();
            let mut nums: Vec<i64> = m.days_of_month.iter().filter_map(Value::as_i64).collect();
            nums.sort_unstable();
            for d in nums {
                list.push(d.to_string());
            }
            // Only lastDay1 maps to cron's L; lastDay2-4 are not supported by cron (as upstream).
            if m.days_of_month
                .iter()
                .any(|d| d.as_str() == Some("lastDay1"))
            {
                list.push("L".into());
            }
            list.dedup();
            format!("{minute} {hour} {} * *", list.join(","))
        }
        _ => return None,
    };
    Some((cron, duration))
}

/// Upstream `validateCron`.
pub fn validate_cron(pattern: &str) -> anyhow::Result<()> {
    Cron::from_str(pattern)
        .map(|_| ())
        .map_err(|e| anyhow::anyhow!("{e}"))
}

/// Whether a window of the schedule is running at `now` (upstream `getRunningTimeslot`).
fn running(m: &Maintenance, now: DateTime<Utc>, tz: Tz) -> Option<bool> {
    let (pattern, duration) = schedule(m)?;
    let cron = Cron::from_str(&pattern).ok()?;
    let local_now = now.with_timezone(&tz);
    let mut start = cron.find_previous_occurrence(&local_now, true).ok()?;
    if m.strategy == "recurring-interval" {
        // Croner's startAt + interval_day gate, anchored on the start date (no last_start_date column).
        let interval = i64::from(m.interval_day.unwrap_or(1).max(1));
        let anchor = m.start_date.map(|d| d.with_timezone(&tz).date_naive());
        loop {
            match anchor {
                Some(a) if start.date_naive() < a => return Some(false),
                Some(a) if (start.date_naive() - a).num_days() % interval != 0 => {
                    start = cron.find_previous_occurrence(&start, false).ok()?;
                }
                _ => break,
            }
        }
    }
    let start = start.with_timezone(&Utc);
    Some(now >= start && now < start + Duration::seconds(duration))
}

/// Status with an explicit server timezone (for SAME_AS_SERVER).
pub(crate) fn status_in(m: &Maintenance, now: DateTime<Utc>, server_tz: Tz) -> String {
    if !m.active {
        return "inactive".into();
    }
    if m.strategy == "manual" {
        return "under-maintenance".into();
    }
    if m.start_date.is_some_and(|d| now < d) {
        return "scheduled".into();
    }
    if m.end_date.is_some_and(|d| now > d) {
        return "ended".into();
    }
    if m.strategy == "single" {
        return "under-maintenance".into();
    }
    match running(m, now, timezone(m, server_tz)) {
        Some(true) => "under-maintenance".into(),
        Some(false) => "scheduled".into(),
        None => "unknown".into(),
    }
}

/// under-maintenance | scheduled | ended | inactive | unknown
/// `SAME_AS_SERVER` resolves through the `TZ` env var here; the engine also reads the `serverTimezone` setting.
pub fn status(m: &Maintenance, now: DateTime<Utc>) -> String {
    status_in(m, now, env_timezone())
}

fn json_vec<T: serde::de::DeserializeOwned>(v: Value) -> Vec<T> {
    serde_json::from_value(v).unwrap_or_default()
}

async fn linked(db: &PgPool, monitor_id: i64) -> anyhow::Result<Vec<Maintenance>> {
    let rows = sqlx::query(
        "SELECT m.id, m.title, m.description, m.strategy, m.active, m.start_date, m.end_date, m.start_time, m.end_time,
                m.weekdays, m.days_of_month, m.interval_day, m.cron, m.duration, m.timezone
         FROM maintenance m JOIN monitor_maintenance mm ON mm.maintenance_id = m.id WHERE mm.monitor_id = $1",
    )
    .bind(monitor_id)
    .fetch_all(db)
    .await?;
    rows.iter()
        .map(|r| {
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
                weekdays: json_vec(r.try_get("weekdays")?),
                days_of_month: json_vec(r.try_get("days_of_month")?),
                interval_day: r.try_get("interval_day")?,
                cron: r.try_get("cron")?,
                duration: r.try_get("duration")?,
                timezone: r.try_get("timezone")?,
                monitor_ids: vec![monitor_id],
                ..Default::default()
            })
        })
        .collect()
}

/// Upstream `Monitor.isUnderMaintenance`: own windows, then the parent group's (recursively).
pub async fn is_under_maintenance(db: &PgPool, monitor_id: i64) -> anyhow::Result<bool> {
    let tz = server_timezone(db).await?;
    let now = Utc::now();
    let mut id = Some(monitor_id);
    let mut seen = Vec::new();
    while let Some(current) = id {
        if seen.contains(&current) {
            break; // parent cycle guard
        }
        seen.push(current);
        if linked(db, current)
            .await?
            .iter()
            .any(|m| status_in(m, now, tz) == "under-maintenance")
        {
            return Ok(true);
        }
        id = sqlx::query_scalar::<_, Option<i64>>("SELECT parent_id FROM monitors WHERE id = $1")
            .bind(current)
            .fetch_optional(db)
            .await?
            .flatten();
    }
    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s)
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_else(|e| panic!("{s}: {e}"))
    }

    fn m(strategy: &str) -> Maintenance {
        Maintenance {
            strategy: strategy.into(),
            active: true,
            timezone: Some("UTC".into()),
            ..Default::default()
        }
    }

    fn st(m: &Maintenance, now: &str) -> String {
        status_in(m, at(now), Tz::UTC)
    }

    #[test]
    fn calc_duration_cases() {
        assert_eq!(calc_duration("10:00", "12:30"), Some(9000));
        assert_eq!(calc_duration("23:00", "01:00"), Some(7200));
    }

    #[test]
    fn inactive_and_manual() {
        let mut x = m("manual");
        assert_eq!(st(&x, "2024-01-01T00:00:00Z"), "under-maintenance");
        x.active = false;
        assert_eq!(st(&x, "2024-01-01T00:00:00Z"), "inactive");
    }

    #[test]
    fn single_strategy() {
        let mut x = m("single");
        assert_eq!(st(&x, "2024-01-01T00:00:00Z"), "under-maintenance");
        x.start_date = Some(at("2024-01-02T00:00:00Z"));
        x.end_date = Some(at("2024-01-03T00:00:00Z"));
        assert_eq!(st(&x, "2024-01-01T00:00:00Z"), "scheduled");
        assert_eq!(st(&x, "2024-01-02T12:00:00Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-01-04T00:00:00Z"), "ended");
    }

    #[test]
    fn unknown_without_schedule() {
        assert_eq!(st(&m("recurring"), "2024-01-01T00:00:00Z"), "unknown");
    }

    #[test]
    fn cron_with_duration() {
        let mut x = m("cron");
        x.cron = Some("30 3 * * *".into());
        x.duration = Some(60);
        assert_eq!(st(&x, "2024-01-01T03:29:00Z"), "scheduled");
        assert_eq!(st(&x, "2024-01-01T03:30:00Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-01-01T04:29:59Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-01-01T04:30:00Z"), "scheduled");
    }

    #[test]
    fn cron_respects_timezone() {
        let mut x = m("cron");
        x.cron = Some("0 9 * * *".into());
        x.duration = Some(30);
        x.timezone = Some("Asia/Hong_Kong".into()); // 09:00 HKT = 01:00 UTC
        assert_eq!(st(&x, "2024-01-01T01:10:00Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-01-01T09:10:00Z"), "scheduled");
        // SAME_AS_SERVER uses the server timezone.
        x.timezone = Some("SAME_AS_SERVER".into());
        assert_eq!(
            status_in(
                &x,
                at("2024-01-01T01:10:00Z"),
                "Asia/Hong_Kong".parse().unwrap_or(Tz::UTC)
            ),
            "under-maintenance"
        );
        assert_eq!(
            status_in(&x, at("2024-01-01T01:10:00Z"), Tz::UTC),
            "scheduled"
        );
    }

    #[test]
    fn recurring_weekday_includes_sunday_as_7() {
        let mut x = m("recurring-weekday");
        x.start_time = Some("22:00".into());
        x.end_time = Some("02:00".into()); // crosses midnight
        x.weekdays = vec![7, 1];
        // 2024-01-07 is a Sunday.
        assert_eq!(st(&x, "2024-01-07T23:00:00Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-01-08T01:59:00Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-01-08T02:00:00Z"), "scheduled");
        // Tuesday 22:30: not selected.
        assert_eq!(st(&x, "2024-01-09T22:30:00Z"), "scheduled");
    }

    #[test]
    fn recurring_day_of_month_with_last_day() {
        let mut x = m("recurring-day-of-month");
        x.start_time = Some("01:00".into());
        x.end_time = Some("02:00".into());
        x.days_of_month = vec![json!(15), json!("lastDay1"), json!("lastDay2")];
        assert_eq!(st(&x, "2024-02-15T01:30:00Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-02-29T01:30:00Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-02-28T01:30:00Z"), "scheduled");
        assert_eq!(st(&x, "2024-02-15T02:30:00Z"), "scheduled");
    }

    #[test]
    fn recurring_interval_every_three_days() {
        let mut x = m("recurring-interval");
        x.start_time = Some("12:00".into());
        x.end_time = Some("13:00".into());
        x.interval_day = Some(3);
        x.start_date = Some(at("2024-01-01T00:00:00Z"));
        assert_eq!(st(&x, "2024-01-01T12:30:00Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-01-02T12:30:00Z"), "scheduled");
        assert_eq!(st(&x, "2024-01-03T12:30:00Z"), "scheduled");
        assert_eq!(st(&x, "2024-01-04T12:30:00Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-01-04T13:30:00Z"), "scheduled");
    }

    /// Without a start date there is no anchor (upstream uses last_start_date, which the DTO lacks):
    /// the window then opens every day.
    #[test]
    fn recurring_interval_without_start_date_runs_daily() {
        let mut x = m("recurring-interval");
        x.start_time = Some("12:00".into());
        x.end_time = Some("13:00".into());
        x.interval_day = Some(3);
        assert_eq!(st(&x, "2024-01-01T12:30:00Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-01-02T12:30:00Z"), "under-maintenance");
    }

    #[test]
    fn end_date_ends_recurring() {
        let mut x = m("cron");
        x.cron = Some("* * * * *".into());
        x.duration = Some(10);
        x.end_date = Some(at("2024-01-01T00:00:00Z"));
        assert_eq!(st(&x, "2024-01-02T00:00:00Z"), "ended");
    }

    #[test]
    fn validate_cron_cases() {
        assert!(validate_cron("*/5 * * * *").is_ok());
        assert!(validate_cron("not a cron").is_err());
        // Upstream's recurring-interval pattern has a double space.
        assert!(validate_cron("0 12  * * *").is_ok());
    }
}
