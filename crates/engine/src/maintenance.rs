//! Maintenance status (upstream server/model/maintenance.js).
//! Upstream keeps the status in timers; here it is computed from `now`: a cron/recurring window
//! is running when the latest start at or before `now` is less than `duration` ago.
use std::str::FromStr;

use chrono::{DateTime, Duration, NaiveDate, NaiveTime, Utc};
use chrono_tz::Tz;
use croner::Cron;
use ruptime_core::{Maintenance, MaintenanceTimeslot};
use serde_json::Value;
use sqlx::{PgPool, Row};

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

/// Day gate of `recurring-interval`: every `interval_day` days counted from the start date, or
/// from the creation date when there is none. `None` = every day.
fn interval_gate(m: &Maintenance, tz: Tz) -> Option<(NaiveDate, i64)> {
    if m.strategy != "recurring-interval" {
        return None;
    }
    let anchor = m.start_date.or(m.created_at)?;
    Some((
        anchor.with_timezone(&tz).date_naive(),
        i64::from(m.interval_day.unwrap_or(1).max(1)),
    ))
}

/// The windows around `now`: start of the latest one that began at or before `now`, start of
/// the next one, and the window length in seconds. `None` when the schedule is unusable.
/// Runs on every beat of every linked monitor, so each bad (maintenance, pattern) pair is logged once per
/// process; the window never starts until the pattern is fixed (croner 5 is stricter than 3).
fn warn_once(id: i64, pattern: &str, e: &croner::errors::CronError) {
    static WARNED: std::sync::Mutex<Vec<(i64, String)>> = std::sync::Mutex::new(Vec::new());
    let mut warned = WARNED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !warned.iter().any(|(i, p)| *i == id && p == pattern) {
        warned.push((id, pattern.to_owned()));
        tracing::warn!(target: "maintenance", "maintenance {id}: invalid cron {pattern:?}, the window will not start: {e}");
    }
}

#[expect(
    clippy::type_complexity,
    reason = "one private helper, a struct would only rename the tuple"
)]
fn windows(
    m: &Maintenance,
    now: DateTime<Utc>,
    tz: Tz,
) -> Option<(Option<DateTime<Utc>>, Option<DateTime<Utc>>, i64)> {
    let (pattern, duration) = schedule(m)?;
    let cron = Cron::from_str(&pattern)
        .inspect_err(|e| warn_once(m.id, &pattern, e))
        .ok()?;
    let local_now = now.with_timezone(&tz);
    let gate = interval_gate(m, tz);
    // A gated pattern fires once a day, so `interval` steps always reach a matching day.
    let steps = gate.map_or(1, |(_, interval)| interval + 1);

    let mut previous = None;
    let mut at = cron.find_previous_occurrence(&local_now, true).ok();
    for _ in 0..steps {
        let Some(start) = at else { break };
        match gate.map(|(anchor, interval)| ((start.date_naive() - anchor).num_days(), interval)) {
            Some((days, _)) if days < 0 => break,
            Some((days, interval)) if days % interval != 0 => {
                at = cron.find_previous_occurrence(&start, false).ok();
            }
            _ => {
                previous = Some(start.with_timezone(&Utc));
                break;
            }
        }
    }

    let mut next = None;
    let mut from = local_now;
    for _ in 0..=steps {
        let Ok(start) = cron.find_next_occurrence(&from, false) else {
            break;
        };
        match gate.map(|(anchor, interval)| ((start.date_naive() - anchor).num_days(), interval)) {
            // Before the anchor day: continue from there.
            Some((days, _)) if days < 0 => from = start + Duration::days(-days - 1),
            Some((days, interval)) if days % interval != 0 => from = start,
            _ => {
                next = Some(start.with_timezone(&Utc));
                break;
            }
        }
    }
    Some((previous, next, duration))
}

fn parse_tz(server_tz: &str) -> Tz {
    server_tz.parse().unwrap_or(Tz::UTC)
}

/// Status with the server timezone already parsed.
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
    match windows(m, now, timezone(m, server_tz)) {
        Some((Some(start), _, duration)) if now < start + Duration::seconds(duration) => {
            "under-maintenance".into()
        }
        Some(_) => "scheduled".into(),
        None => "unknown".into(),
    }
}

/// under-maintenance | scheduled | ended | inactive | unknown
/// `server_tz` (IANA name, see `crate::server_timezone`) is what `SAME_AS_SERVER` resolves to.
pub fn status(m: &Maintenance, now: DateTime<Utc>, server_tz: &str) -> String {
    status_in(m, now, parse_tz(server_tz))
}

/// Upstream `timeslotList`: nothing for manual, the date range for single, else the running
/// window (if any) followed by the next one. Inactive schedules have none (upstream: no job).
pub fn timeslots(m: &Maintenance, now: DateTime<Utc>, server_tz: &str) -> Vec<MaintenanceTimeslot> {
    if m.strategy == "single" {
        return vec![MaintenanceTimeslot {
            start_date: m.start_date,
            end_date: m.end_date,
        }];
    }
    if !m.active || m.strategy == "manual" {
        return vec![];
    }
    let Some((previous, next, duration)) = windows(m, now, timezone(m, parse_tz(server_tz))) else {
        return vec![];
    };
    let duration = Duration::seconds(duration);
    previous
        .filter(|start| now < *start + duration)
        .into_iter()
        .chain(next)
        .map(|start| MaintenanceTimeslot {
            start_date: Some(start),
            end_date: Some(start + duration),
        })
        .collect()
}

/// Fill the computed fields: `status`, `timeslots`, `timezone_offset` (of the effective timezone
/// at `now`, e.g. "+01:00") and `duration_minutes` (length of one recurring/cron window).
pub fn describe(m: &mut Maintenance, now: DateTime<Utc>, server_tz: &str) {
    let tz = timezone(m, parse_tz(server_tz));
    m.status = status(m, now, server_tz);
    m.timeslots = timeslots(m, now, server_tz);
    m.timezone_offset = Some(now.with_timezone(&tz).format("%:z").to_string());
    m.duration_minutes = schedule(m).map(|(_, seconds)| seconds / 60);
}

fn json_vec<T: serde::de::DeserializeOwned>(v: Value) -> Vec<T> {
    serde_json::from_value(v).unwrap_or_default()
}

const COLS: &str = "m.id, m.title, m.description, m.strategy, m.active, m.start_date, m.end_date, m.start_time, \
    m.end_time, m.weekdays, m.days_of_month, m.interval_day, m.cron, m.duration, m.timezone, m.created_at, m.notify";

fn from_row(r: &sqlx::postgres::PgRow) -> sqlx::Result<Maintenance> {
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
        created_at: r.try_get("created_at")?,
        notify: r.try_get("notify")?,
        ..Default::default()
    })
}

/// Maintenances linked to the monitor or any group above it, in one query (checks run this every beat).
async fn linked(db: &PgPool, monitor_id: i64) -> anyhow::Result<Vec<Maintenance>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "WITH RECURSIVE chain(id, n) AS (
             SELECT $1::bigint, 0
             UNION ALL
             SELECT m.parent_id, c.n + 1 FROM monitors m JOIN chain c ON m.id = c.id
             WHERE m.parent_id IS NOT NULL AND c.n < 64
         )
         SELECT DISTINCT {COLS}
         FROM maintenance m JOIN monitor_maintenance mm ON mm.maintenance_id = m.id
         WHERE mm.monitor_id IN (SELECT id FROM chain)"
    )))
    .bind(monitor_id)
    .fetch_all(db)
    .await?;
    rows.iter()
        .map(|r| {
            let mut m = from_row(r)?;
            m.monitor_ids = vec![monitor_id];
            Ok(m)
        })
        .collect()
}

/// Active windows that announce themselves (see `maintenance_notices`).
pub(crate) async fn notify_windows(db: &PgPool) -> anyhow::Result<Vec<Maintenance>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM maintenance m WHERE m.notify AND m.active"
    )))
    .fetch_all(db)
    .await?;
    Ok(rows.iter().map(from_row).collect::<sqlx::Result<_>>()?)
}

/// Upstream `Monitor.isUnderMaintenance`: own windows, then the parent group's (recursively).
pub async fn is_under_maintenance(db: &PgPool, monitor_id: i64) -> anyhow::Result<bool> {
    let list = linked(db, monitor_id).await?;
    if list.is_empty() {
        return Ok(false); // the usual case: no time zone lookup
    }
    let tz = crate::server_tz(db).await;
    let now = Utc::now();
    Ok(list
        .iter()
        .any(|m| status_in(m, now, tz) == "under-maintenance"))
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

    /// Without a start date the creation date anchors the interval; with neither it is daily.
    #[test]
    fn recurring_interval_without_start_date_is_anchored_on_creation() {
        let mut x = m("recurring-interval");
        x.start_time = Some("12:00".into());
        x.end_time = Some("13:00".into());
        x.interval_day = Some(3);
        assert_eq!(st(&x, "2024-01-01T12:30:00Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-01-02T12:30:00Z"), "under-maintenance");
        x.created_at = Some(at("2024-01-01T18:00:00Z"));
        assert_eq!(st(&x, "2024-01-01T12:30:00Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-01-02T12:30:00Z"), "scheduled");
        assert_eq!(st(&x, "2024-01-03T12:30:00Z"), "scheduled");
        assert_eq!(st(&x, "2024-01-04T12:30:00Z"), "under-maintenance");
        assert_eq!(
            slots(&x, "2024-01-02T12:30:00Z", "UTC"),
            vec![("2024-01-04T12:00:00Z".into(), "2024-01-04T13:00:00Z".into())]
        );
        // The anchor day is taken in the maintenance timezone.
        x.created_at = Some(at("2023-12-31T23:30:00Z"));
        x.timezone = Some("Europe/Vienna".into()); // created 2024-01-01 00:30 local
        assert_eq!(st(&x, "2024-01-01T11:30:00Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-01-02T11:30:00Z"), "scheduled");
    }

    fn slots(m: &Maintenance, now: &str, server_tz: &str) -> Vec<(String, String)> {
        let fmt = |d: Option<DateTime<Utc>>| {
            d.map(|d| d.to_rfc3339_opts(chrono::SecondsFormat::Secs, true))
                .unwrap_or_default()
        };
        timeslots(m, at(now), server_tz)
            .into_iter()
            .map(|s| (fmt(s.start_date), fmt(s.end_date)))
            .collect()
    }

    #[test]
    fn timeslots_running_and_next() {
        let mut x = m("cron");
        x.cron = Some("30 3 * * *".into());
        x.duration = Some(60);
        let day = |d: u32| {
            (
                format!("2024-01-{d:02}T03:30:00Z"),
                format!("2024-01-{d:02}T04:30:00Z"),
            )
        };
        assert_eq!(slots(&x, "2024-01-01T03:00:00Z", "UTC"), vec![day(1)]);
        assert_eq!(
            slots(&x, "2024-01-01T04:00:00Z", "UTC"),
            vec![day(1), day(2)]
        );
        assert_eq!(slots(&x, "2024-01-01T05:00:00Z", "UTC"), vec![day(2)]);
        x.active = false;
        assert!(slots(&x, "2024-01-01T04:00:00Z", "UTC").is_empty());

        assert!(slots(&m("manual"), "2024-01-01T04:00:00Z", "UTC").is_empty());
        let mut single = m("single");
        single.start_date = Some(at("2024-01-02T00:00:00Z"));
        single.end_date = Some(at("2024-01-03T00:00:00Z"));
        assert_eq!(
            slots(&single, "2024-01-01T00:00:00Z", "UTC"),
            vec![("2024-01-02T00:00:00Z".into(), "2024-01-03T00:00:00Z".into())]
        );
    }

    #[test]
    fn describe_fills_computed_fields_with_the_server_timezone() {
        let mut x = m("recurring-weekday");
        x.timezone = Some("SAME_AS_SERVER".into());
        x.start_time = Some("09:00".into());
        x.end_time = Some("10:30".into());
        x.weekdays = vec![1]; // 2024-01-01 is a Monday; 09:00 Vienna = 08:00 UTC
        describe(&mut x, at("2024-01-01T08:15:00Z"), "Europe/Vienna");
        assert_eq!(x.status, "under-maintenance");
        assert_eq!(x.timezone_offset.as_deref(), Some("+01:00"));
        assert_eq!(x.duration_minutes, Some(90));
        assert_eq!(x.timeslots.len(), 2);
        assert_eq!(x.timeslots[0].start_date, Some(at("2024-01-01T08:00:00Z")));
        assert_eq!(x.timeslots[1].start_date, Some(at("2024-01-08T08:00:00Z")));
        assert_eq!(status(&x, at("2024-01-01T08:15:00Z"), "UTC"), "scheduled");
        // Summer time, and an unknown server zone falls back to UTC.
        describe(&mut x, at("2024-07-01T12:00:00Z"), "Europe/Vienna");
        assert_eq!(x.timezone_offset.as_deref(), Some("+02:00"));
        describe(&mut x, at("2024-07-01T12:00:00Z"), "Nowhere/Land");
        assert_eq!(x.timezone_offset.as_deref(), Some("+00:00"));
        let mut manual = m("manual");
        describe(&mut manual, at("2024-07-01T12:00:00Z"), "UTC");
        assert_eq!(manual.duration_minutes, None);
    }

    /// Europe/Vienna 2024-03-31: 02:00 -> 03:00, so 02:30 does not exist that night.
    #[test]
    fn dst_window_in_a_skipped_hour() {
        let mut x = m("recurring-interval");
        x.timezone = Some("Europe/Vienna".into());
        x.start_time = Some("02:30".into());
        x.end_time = Some("03:30".into());
        x.interval_day = Some(1);
        // The day before: 02:30 CET = 01:30 UTC.
        assert_eq!(st(&x, "2024-03-30T01:45:00Z"), "under-maintenance");
        // The window still happens once that night, an hour long, when the clock jumps.
        assert_eq!(st(&x, "2024-03-31T00:59:00Z"), "scheduled");
        assert_eq!(st(&x, "2024-03-31T01:10:00Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-03-31T01:59:00Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-03-31T02:05:00Z"), "scheduled");
        assert_eq!(
            slots(&x, "2024-03-30T12:00:00Z", "UTC"),
            vec![("2024-03-31T01:00:00Z".into(), "2024-03-31T02:00:00Z".into())]
        );
        // The day after: 02:30 CEST = 00:30 UTC.
        assert_eq!(st(&x, "2024-04-01T00:45:00Z"), "under-maintenance");
    }

    /// Europe/Vienna 2024-10-27: 03:00 -> 02:00, so 02:30 happens twice (00:30 and 01:30 UTC).
    #[test]
    fn dst_window_in_a_repeated_hour() {
        let mut x = m("recurring-interval");
        x.timezone = Some("Europe/Vienna".into());
        x.start_time = Some("02:30".into());
        x.end_time = Some("02:50".into());
        x.interval_day = Some(1);
        // Runs once, at the first 02:30.
        assert_eq!(st(&x, "2024-10-27T00:35:00Z"), "under-maintenance");
        assert_eq!(st(&x, "2024-10-27T00:55:00Z"), "scheduled");
        assert_eq!(st(&x, "2024-10-27T01:35:00Z"), "scheduled");
        assert_eq!(
            slots(&x, "2024-10-27T00:55:00Z", "UTC"),
            vec![("2024-10-28T01:30:00Z".into(), "2024-10-28T01:50:00Z".into())]
        );
        assert_eq!(
            slots(&x, "2024-10-26T12:00:00Z", "UTC"),
            vec![("2024-10-27T00:30:00Z".into(), "2024-10-27T00:50:00Z".into())]
        );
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
