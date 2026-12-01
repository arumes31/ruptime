//! Monitoring engine: scheduler, heartbeats, retries, notifications, maintenance, uptime stats.
//! OWNER: engine agent. Public signatures below are part of port/API.md; keep them.
use std::collections::HashMap;
use std::str::FromStr;
use std::time::Duration;

use ruptime_state::{AppState, EngineCmd};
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

pub use beat::{PushOutcome, is_important_beat, is_important_for_notification, process_push};

/// Runs forever: starts every active monitor, then applies commands.
pub async fn run(state: AppState, mut rx: UnboundedReceiver<EngineCmd>) {
    let mut tasks: HashMap<i64, JoinHandle<()>> = HashMap::new();
    let _retention = tokio::spawn(retention::run(state.clone()));

    match sqlx::query_scalar::<_, i64>("SELECT id FROM monitors WHERE active ORDER BY id")
        .fetch_all(&state.db)
        .await
    {
        Ok(ids) => {
            for id in ids {
                start(&state, &mut tasks, id).await;
            }
        }
        Err(e) => tracing::error!("engine: cannot load monitors: {e:#}"),
    }

    while let Some(cmd) = rx.recv().await {
        match cmd {
            EngineCmd::Restart(id) => start(&state, &mut tasks, id).await,
            EngineCmd::Stop(id) => {
                if let Some(t) = tasks.remove(&id) {
                    t.abort();
                }
                beat::set_next_beat(id, None);
            }
            // Maintenance is evaluated on every beat; nothing is cached.
            EngineCmd::MaintenanceChanged => {}
        }
    }
    for t in tasks.into_values() {
        t.abort();
    }
}

/// (Re)start the loop of one monitor if it and its ancestors are active.
async fn start(state: &AppState, tasks: &mut HashMap<i64, JoinHandle<()>>, id: i64) {
    if let Some(t) = tasks.remove(&id) {
        t.abort();
    }
    beat::set_next_beat(id, None);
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
    let cron = croner::Cron::from_str(pattern).ok()?;
    let now = chrono::Utc::now().with_timezone(&tz);
    let next = cron.find_next_occurrence(&now, false).ok()?;
    (next - now).to_std().ok()
}
