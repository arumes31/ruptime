//! Monitoring engine: scheduler, heartbeats, retries, notifications, maintenance, uptime stats.
//! OWNER: engine agent. Public signatures below are part of port/API.md; keep them.
use std::collections::hash_map::RandomState;
use std::collections::{HashMap, VecDeque};
use std::hash::{BuildHasher, Hasher};
use std::ops::RangeInclusive;
use std::str::FromStr;
use std::time::Duration;

use ruptime_state::{AppState, EngineCmd};
use sqlx::PgPool;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::task::JoinHandle;

pub mod beat;
pub mod conditions;
pub mod domain_expiry;
pub mod maintenance;
pub mod notify;
pub mod retention;
mod tls;
pub mod uptime;

pub use beat::{
    PushOutcome, is_important_beat, is_important_for_notification, process_push, process_push_with,
};

/// Upstream `getTimezone` order without the guess: env `TZ`, then the setting, then "UTC".
/// Names that are not valid IANA zones are skipped.
fn resolve_timezone(env: Option<&str>, setting: Option<&str>) -> String {
    [env, setting]
        .into_iter()
        .flatten()
        .find(|tz| tz.parse::<chrono_tz::Tz>().is_ok())
        .unwrap_or("UTC")
        .to_string()
}

/// The server timezone as an IANA name: env `TZ` if valid, else setting `serverTimezone`, else "UTC".
pub async fn server_timezone(db: &PgPool) -> String {
    let env = std::env::var("TZ").ok();
    let setting = match ruptime_state::get_setting(db, "serverTimezone").await {
        Ok(v) => v,
        Err(e) => {
            tracing::warn!("timezone: cannot read serverTimezone: {e}");
            None
        }
    };
    resolve_timezone(
        env.as_deref(),
        setting.as_ref().and_then(serde_json::Value::as_str),
    )
}

pub(crate) async fn server_tz(db: &PgPool) -> chrono_tz::Tz {
    server_timezone(db)
        .await
        .parse()
        .unwrap_or(chrono_tz::Tz::UTC)
}

/// Runs forever: starts every active monitor, then applies commands.
pub async fn run(state: AppState, rx: UnboundedReceiver<EngineCmd>) {
    // Upstream waits a random 300-1000 ms between monitor starts at boot (capped, see `boot_delay`).
    run_staggered(state, rx, 300..=1000).await;
}

fn jitter(ms: &RangeInclusive<u64>) -> Duration {
    let span = ms.end().saturating_sub(*ms.start()).saturating_add(1);
    // A fresh RandomState is randomly keyed: enough randomness for a start delay.
    let r = RandomState::new().build_hasher().finish();
    Duration::from_millis(ms.start().saturating_add(r % span))
}

/// The whole boot spreads over at most this long, however many monitors there are.
const BOOT_SPREAD: Duration = Duration::from_secs(30);

/// Delay before the next boot start: the jitter, cut so `count` starts fit into [`BOOT_SPREAD`].
fn boot_delay(ms: &RangeInclusive<u64>, count: usize) -> Duration {
    let cap = BOOT_SPREAD / u32::try_from(count.max(1)).unwrap_or(u32::MAX);
    jitter(ms).min(cap)
}

/// Descendants of a monitor, parents before children.
async fn descendants(db: &PgPool, id: i64) -> Vec<i64> {
    let res = sqlx::query_scalar(
        "WITH RECURSIVE d(id, depth) AS (
             SELECT id, 1 FROM monitors WHERE parent_id = $1
             UNION ALL
             SELECT m.id, d.depth + 1 FROM monitors m JOIN d ON m.parent_id = d.id WHERE d.depth < 100
         ) SELECT id FROM d GROUP BY id ORDER BY min(depth), id",
    )
    .bind(id)
    .fetch_all(db)
    .await;
    res.unwrap_or_else(|e| {
        tracing::error!("engine: cannot load descendants of monitor {id}: {e:#}");
        vec![]
    })
}

fn stop(tasks: &mut HashMap<i64, JoinHandle<()>>, id: i64) {
    if let Some(t) = tasks.remove(&id) {
        t.abort();
    }
    beat::set_next_beat(id, None);
}

/// `run` with the boot delay between monitor starts given in milliseconds (tests pass `0..=0`).
#[doc(hidden)]
pub async fn run_staggered(
    state: AppState,
    mut rx: UnboundedReceiver<EngineCmd>,
    stagger_ms: RangeInclusive<u64>,
) {
    let mut tasks: HashMap<i64, JoinHandle<()>> = HashMap::new();
    let _retention = tokio::spawn(retention::run(state.clone()));
    maintenance::warn_invalid_cron(&state.db).await;

    let mut boot: VecDeque<i64> =
        match sqlx::query_scalar::<_, i64>("SELECT id FROM monitors WHERE active ORDER BY id")
            .fetch_all(&state.db)
            .await
        {
            Ok(ids) => ids.into(),
            Err(e) => {
                tracing::error!("engine: cannot load monitors: {e:#}");
                VecDeque::new()
            }
        };
    let boot_count = boot.len();
    let next_boot = tokio::time::sleep(Duration::ZERO);
    tokio::pin!(next_boot);

    loop {
        tokio::select! {
            cmd = rx.recv() => match cmd {
                None => break,
                Some(EngineCmd::Restart(id)) => {
                    start(&state, &mut tasks, id).await;
                    // A group only carries its own `active`: bring the subtree in line with it.
                    // Running descendants keep their loop, so editing a group does not re-check them.
                    for d in descendants(&state.db, id).await {
                        let running = tasks.get(&d).is_some_and(|t| !t.is_finished());
                        match beat::is_active(&state.db, d).await {
                            Ok(true) if !running => start(&state, &mut tasks, d).await,
                            Ok(false) => stop(&mut tasks, d),
                            Ok(true) => {}
                            Err(e) => tracing::error!("engine: monitor {d}: {e:#}"),
                        }
                    }
                }
                Some(EngineCmd::Stop(id)) => {
                    stop(&mut tasks, id);
                    for d in descendants(&state.db, id).await {
                        stop(&mut tasks, d);
                    }
                }
                // Maintenance is evaluated on every beat; nothing is cached.
                Some(EngineCmd::MaintenanceChanged) => {}
            },
            () = &mut next_boot, if !boot.is_empty() => {
                // Commands are served during the boot; skip what a Restart already started.
                if let Some(id) = boot.pop_front()
                    && !tasks.contains_key(&id)
                {
                    start(&state, &mut tasks, id).await;
                }
                next_boot
                    .as_mut()
                    .reset(tokio::time::Instant::now() + boot_delay(&stagger_ms, boot_count));
            }
        }
    }
    for t in tasks.into_values() {
        t.abort();
    }
}

/// (Re)start the loop of one monitor if it and its ancestors are active.
async fn start(state: &AppState, tasks: &mut HashMap<i64, JoinHandle<()>>, id: i64) {
    stop(tasks, id);
    let monitor = match beat::is_active(&state.db, id).await {
        Ok(true) => beat::load_monitor(&state.db, id).await,
        Ok(false) => return,
        Err(e) => Err(e),
    };
    match monitor {
        Ok(Some(m)) => {
            tasks.insert(id, tokio::spawn(monitor_loop(state.clone(), m)));
        }
        Ok(None) => {}
        Err(e) => tracing::error!("engine: cannot start monitor {id}: {e:#}"),
    }
}

async fn monitor_loop(state: AppState, monitor: ruptime_core::Monitor) {
    let interval = Duration::from_secs(u64::try_from(monitor.interval.max(1)).unwrap_or(1));
    let mut ls = beat::LoopState::default();
    // Push monitors wait one interval before the first check.
    if monitor.kind == "push" {
        beat::set_next_beat(
            monitor.id,
            chrono::Duration::from_std(interval)
                .ok()
                .map(|d| chrono::Utc::now() + d),
        );
        tokio::time::sleep(interval).await;
    }
    loop {
        let delay = match beat::beat_once(&state, &monitor, &mut ls).await {
            Ok(d) => d,
            Err(e) => {
                tracing::error!(
                    "monitor {} '{}': beat failed, retrying in one interval: {e:#}",
                    monitor.id,
                    monitor.name
                );
                interval
            }
        };
        beat::set_next_beat(
            monitor.id,
            chrono::Duration::from_std(delay)
                .ok()
                .map(|d| chrono::Utc::now() + d),
        );
        tokio::time::sleep(delay).await;
    }
}

/// Next run of a cron pattern in the server timezone.
pub(crate) fn next_run(pattern: &str, tz: chrono_tz::Tz) -> Option<Duration> {
    let cron = croner::Cron::from_str(pattern)
        .inspect_err(|e| tracing::warn!("invalid cron {pattern:?}: {e}"))
        .ok()?;
    let now = chrono::Utc::now().with_timezone(&tz);
    let next = cron.find_next_occurrence(&now, false).ok()?;
    (next - now).to_std().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timezone_order_is_env_setting_utc() {
        let tz = resolve_timezone;
        assert_eq!(
            tz(Some("Europe/Vienna"), Some("Asia/Tokyo")),
            "Europe/Vienna"
        );
        assert_eq!(tz(None, Some("Asia/Tokyo")), "Asia/Tokyo");
        assert_eq!(tz(Some("Not/AZone"), Some("Asia/Tokyo")), "Asia/Tokyo");
        assert_eq!(tz(Some(""), Some("nope")), "UTC");
        assert_eq!(tz(None, None), "UTC");
    }

    #[test]
    fn jitter_stays_in_range() {
        for _ in 0..200 {
            let ms = jitter(&(300..=1000)).as_millis();
            assert!((300..=1000).contains(&ms), "{ms}");
        }
        assert_eq!(jitter(&(0..=0)), Duration::ZERO);
    }

    #[test]
    fn boot_spreads_over_at_most_30_seconds() {
        assert!(boot_delay(&(300..=1000), 2000) * 2000 <= BOOT_SPREAD);
        let few = boot_delay(&(300..=1000), 10).as_millis();
        assert!((300..=1000).contains(&few), "{few}");
        assert_eq!(boot_delay(&(0..=0), 0), Duration::ZERO);
    }
}
