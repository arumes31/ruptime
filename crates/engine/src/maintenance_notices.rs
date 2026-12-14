//! Opt-in maintenance notices (`maintenance.notify`): to the channels of a window's monitors up to
//! an hour before it starts (mails carry an .ics invite) and once it is over. Each window is
//! claimed by a row in `maintenance_notices`, so restarts and several instances send it once.

use std::collections::BTreeMap;
use std::time::Duration as StdDuration;

use chrono::{DateTime, Duration, Utc};
use ruptime_core::{Maintenance, Notification};
use ruptime_state::AppState;
use serde_json::json;

/// How long before a window its start notice goes out.
const LEAD: i64 = 60;

pub(crate) async fn run(state: AppState) {
    loop {
        tokio::time::sleep(StdDuration::from_secs(60)).await;
        if let Err(e) = tick(&state, Utc::now()).await {
            tracing::warn!("maintenance notices: {e:#}");
        }
    }
}

pub async fn tick(state: &AppState, now: DateTime<Utc>) -> anyhow::Result<()> {
    let db = &state.db;
    let tz = crate::server_tz(db).await;
    let server_tz = tz.name().to_string();
    for m in crate::maintenance::notify_windows(db).await? {
        for slot in crate::maintenance::timeslots(&m, now, &server_tz) {
            let (Some(start), Some(end)) = (slot.start_date, slot.end_date) else {
                continue;
            };
            if start <= now {
                // A running window that was extended or shortened ends when it now ends.
                sqlx::query(
                    "UPDATE maintenance_notices SET slot_end = $3
                     WHERE maintenance_id = $1 AND slot_start = $2 AND ended_at IS NULL AND slot_end IS DISTINCT FROM $3",
                )
                .bind(m.id)
                .bind(start)
                .bind(end)
                .execute(db)
                .await?;
            }
            if start <= now || start > now + Duration::minutes(LEAD) {
                continue;
            }
            let claimed = sqlx::query(
                "INSERT INTO maintenance_notices (maintenance_id, slot_start, slot_end) VALUES ($1, $2, $3)
                 ON CONFLICT DO NOTHING",
            )
            .bind(m.id)
            .bind(start)
            .bind(end)
            .execute(db)
            .await?
            .rows_affected()
                == 1;
            if claimed {
                let (names, channels) = match audience(state, m.id).await {
                    Ok(a) => a,
                    Err(e) => {
                        unclaim_start(db, m.id, start).await?;
                        return Err(e);
                    }
                };
                let when =
                    |t: DateTime<Utc>| t.with_timezone(&tz).format("%Y-%m-%d %H:%M %Z").to_string();
                let msg = format!(
                    "Maintenance \"{}\" starts {} and ends {}: {}.",
                    m.title,
                    when(start),
                    when(end),
                    names.join(", ")
                );
                let details = json!({
                    "kind": "maintenance-start", "title": m.title, "description": m.description,
                    "start": start, "end": end, "monitors": names,
                    "ics": ics(&m, start, end, now),
                });
                // Nothing got through: release the claim so the next tick tries again.
                if !channels.is_empty()
                    && !crate::tls::send_all(state, &channels, &msg, details).await
                {
                    unclaim_start(db, m.id, start).await?;
                }
            }
        }
    }
    // Over: claimed by setting ended_at; windows that ended long ago (engine was down) stay quiet.
    let ended: Vec<(i64, DateTime<Utc>, DateTime<Utc>, String)> = sqlx::query_as(
        "UPDATE maintenance_notices n SET ended_at = now() FROM maintenance m
         WHERE m.id = n.maintenance_id AND m.notify AND n.ended_at IS NULL AND n.slot_end <= $1
         RETURNING n.maintenance_id, n.slot_start, n.slot_end, m.title",
    )
    .bind(now)
    .fetch_all(db)
    .await?;
    for (id, start, end, title) in ended {
        if end < now - Duration::minutes(LEAD) {
            continue;
        }
        let (names, channels) = match audience(state, id).await {
            Ok(a) => a,
            Err(e) => {
                tracing::warn!("maintenance notices: {e:#}");
                unclaim_end(db, id, start).await?;
                continue;
            }
        };
        let msg = format!(
            "Maintenance \"{title}\" is over: {} monitored as usual again.",
            names.join(", ")
        );
        let details = json!({
            "kind": "maintenance-end", "title": title, "start": start, "end": end, "monitors": names,
        });
        if !channels.is_empty() && !crate::tls::send_all(state, &channels, &msg, details).await {
            unclaim_end(db, id, start).await?;
        }
    }
    sqlx::query("DELETE FROM maintenance_notices WHERE ended_at < now() - interval '30 days'")
        .execute(db)
        .await?;
    Ok(())
}

/// Release claims whose notice did not go out, so the next tick tries again.
async fn unclaim_start(db: &sqlx::PgPool, id: i64, start: DateTime<Utc>) -> sqlx::Result<()> {
    sqlx::query("DELETE FROM maintenance_notices WHERE maintenance_id = $1 AND slot_start = $2")
        .bind(id)
        .bind(start)
        .execute(db)
        .await
        .map(|_| ())
}

async fn unclaim_end(db: &sqlx::PgPool, id: i64, start: DateTime<Utc>) -> sqlx::Result<()> {
    sqlx::query("UPDATE maintenance_notices SET ended_at = NULL WHERE maintenance_id = $1 AND slot_start = $2")
        .bind(id)
        .bind(start)
        .execute(db)
        .await
        .map(|_| ())
}

/// Names of the window's monitors and the union of their channels. A window on a group covers the
/// monitors below it (see `maintenance::linked`), so their channels are told as well.
async fn audience(
    state: &AppState,
    maintenance_id: i64,
) -> anyhow::Result<(Vec<String>, Vec<Notification>)> {
    let monitors: Vec<(i64, String)> = sqlx::query_as(
        "SELECT mo.id, mo.name FROM monitor_maintenance mm JOIN monitors mo ON mo.id = mm.monitor_id
         WHERE mm.maintenance_id = $1 ORDER BY mo.name",
    )
    .bind(maintenance_id)
    .fetch_all(&state.db)
    .await?;
    let covered: Vec<i64> = sqlx::query_scalar(
        "WITH RECURSIVE d(id, depth) AS (
             SELECT monitor_id, 0 FROM monitor_maintenance WHERE maintenance_id = $1
             UNION ALL
             SELECT m.id, d.depth + 1 FROM monitors m JOIN d ON m.parent_id = d.id WHERE d.depth < 100
         ) SELECT DISTINCT id FROM d",
    )
    .bind(maintenance_id)
    .fetch_all(&state.db)
    .await?;
    let mut channels = BTreeMap::new();
    for id in covered {
        for n in crate::beat::notification_list(&state.db, id).await? {
            channels.insert(n.id, n);
        }
    }
    Ok((
        monitors.into_iter().map(|(_, n)| n).collect(),
        channels.into_values().collect(),
    ))
}

/// An iCalendar (RFC 5545) event for one window.
pub fn ics(
    m: &Maintenance,
    start: DateTime<Utc>,
    end: DateTime<Utc>,
    now: DateTime<Utc>,
) -> String {
    let t = |d: DateTime<Utc>| d.format("%Y%m%dT%H%M%SZ").to_string();
    let text = |s: &str| {
        s.replace('\\', "\\\\")
            .replace(';', "\\;")
            .replace(',', "\\,")
            .replace("\r\n", "\\n")
            .replace(['\r', '\n'], "\\n")
    };
    [
        "BEGIN:VCALENDAR".to_string(),
        "VERSION:2.0".into(),
        "PRODID:-//ruptime//maintenance//EN".into(),
        "METHOD:PUBLISH".into(),
        "BEGIN:VEVENT".into(),
        format!("UID:maintenance-{}-{}@ruptime", m.id, start.timestamp()),
        format!("DTSTAMP:{}", t(now)),
        format!("DTSTART:{}", t(start)),
        format!("DTEND:{}", t(end)),
        format!("SUMMARY:{}", text(&format!("Maintenance: {}", m.title))),
        format!("DESCRIPTION:{}", text(&m.description)),
        "END:VEVENT".into(),
        "END:VCALENDAR".into(),
    ]
    .iter()
    .map(|l| fold(l))
    .collect::<Vec<_>>()
    .join("\r\n")
        + "\r\n"
}

/// Lines longer than 75 octets continue on the next line after a space (RFC 5545 3.1).
fn fold(line: &str) -> String {
    let mut out = String::new();
    let mut len = 0;
    for c in line.chars() {
        if len + c.len_utf8() > 75 {
            out.push_str("\r\n ");
            len = 1;
        }
        out.push(c);
        len += c.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ics_escapes_and_folds() {
        let m = Maintenance {
            id: 3,
            title: "DB upgrade, part 1; ü".into(),
            description: "x".repeat(100),
            ..Default::default()
        };
        let start = DateTime::from_timestamp(1_800_000_000, 0).expect("ts");
        let s = ics(&m, start, start + Duration::hours(2), start);
        assert!(
            s.contains("DTSTART:20270115T080000Z\r\nDTEND:20270115T100000Z\r\n"),
            "{s}"
        );
        assert!(s.contains("SUMMARY:Maintenance: DB upgrade\\, part 1\\; ü\r\n"));
        assert!(s.lines().all(|l| l.trim_end_matches('\r').len() <= 75));
        assert!(s.contains("\r\n x"), "folded");
        assert!(s.ends_with("END:VCALENDAR\r\n"));
    }
}
