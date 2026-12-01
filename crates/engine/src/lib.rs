//! Monitoring engine: scheduler, heartbeats, retries, notifications, maintenance, uptime stats.
//! OWNER: engine agent. Public signatures below are part of port/API.md; keep them.
use kuma_state::{AppState, EngineCmd};
use tokio::sync::mpsc::UnboundedReceiver;

pub mod conditions;
pub mod maintenance;
pub mod notify;
pub mod uptime;

/// Runs forever: starts every active monitor, then applies commands.
pub async fn run(_state: AppState, mut rx: UnboundedReceiver<EngineCmd>) {
    // STUB
    while rx.recv().await.is_some() {}
}
