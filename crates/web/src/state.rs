//! Global client state, fed by REST snapshots and `/api/ws` live events. OWNER: web-core agent.
//!
//! `app()` returns a `Copy` handle of signals usable anywhere (components, async tasks).
//! Pages behind login call nothing: `components::layout::Layout` runs the auth guard and `ensure_loaded()`.
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};

use leptos::prelude::*;
use ruptime_core::{
    AuthStatus, Heartbeat, JsonMap, LiveEvent, Me, Monitor, MonitorTypeInfo, Notification,
    ProviderInfo, ServerInfo, Tag, UptimeSummary,
};

use crate::api;

/// Beats kept per monitor (same as upstream's heartbeat list).
pub const MAX_BEATS: usize = 100;
/// Beats per monitor in the start snapshot (the list bars show fewer).
const SNAPSHOT_BEATS: usize = 40;

#[derive(Clone, Copy)]
pub struct AppState {
    /// Result of GET /api/auth/status (None until checked).
    pub auth: RwSignal<Option<AuthStatus>>,
    pub monitors: RwSignal<BTreeMap<i64, Monitor>>,
    /// monitor id -> recent beats, oldest first.
    pub heartbeats: RwSignal<HashMap<i64, Vec<Heartbeat>>>,
    /// Important beats received live since load (newest last).
    pub important_live: RwSignal<Vec<Heartbeat>>,
    pub uptime: RwSignal<HashMap<i64, UptimeSummary>>,
    pub monitor_types: RwSignal<Vec<MonitorTypeInfo>>,
    pub providers: RwSignal<Vec<ProviderInfo>>,
    pub settings: RwSignal<JsonMap>,
    pub server_info: RwSignal<Option<ServerInfo>>,
    pub tags: RwSignal<Vec<Tag>>,
    pub notifications: RwSignal<Vec<Notification>>,
    /// Bumped on `LiveEvent::MaintenanceChanged`; maintenance pages can track it to refetch.
    pub maintenance_rev: RwSignal<u32>,
    /// Bumped when a monitor's last status changes (filters and counts track this instead of every beat).
    pub status_rev: RwSignal<u64>,
    /// The first REST snapshot has arrived.
    pub loaded: RwSignal<bool>,
    pub ws_connected: RwSignal<bool>,
}

thread_local! {
    // Touched from main() before mount so the signals have no reactive owner and are never disposed.
    static STATE: AppState = AppState {
        auth: RwSignal::new(None),
        monitors: RwSignal::new(BTreeMap::new()),
        heartbeats: RwSignal::new(HashMap::new()),
        important_live: RwSignal::new(Vec::new()),
        uptime: RwSignal::new(HashMap::new()),
        monitor_types: RwSignal::new(Vec::new()),
        providers: RwSignal::new(Vec::new()),
        settings: RwSignal::new(JsonMap::new()),
        server_info: RwSignal::new(None),
        tags: RwSignal::new(Vec::new()),
        notifications: RwSignal::new(Vec::new()),
        maintenance_rev: RwSignal::new(0),
        status_rev: RwSignal::new(0),
        loaded: RwSignal::new(false),
        ws_connected: RwSignal::new(false),
    };
    static STARTED: Cell<bool> = const { Cell::new(false) };
    // Live events that arrive while a snapshot is loading; replayed after it is installed so the
    // (possibly older) snapshot cannot overwrite them.
    static RELOADING: Cell<u32> = const { Cell::new(0) };
    static BUFFER: RefCell<Vec<LiveEvent>> = const { RefCell::new(Vec::new()) };
}

pub fn app() -> AppState {
    STATE.with(|s| *s)
}

impl AppState {
    /// Display name of a monitor id.
    pub fn monitor_name(&self, id: i64) -> String {
        self.monitors
            .with(|m| m.get(&id).map(|m| m.name.clone()))
            .unwrap_or_default()
    }

    /// Last beat of a monitor (reactive).
    pub fn last_beat(&self, id: i64) -> Option<Heartbeat> {
        self.heartbeats
            .with(|h| h.get(&id).and_then(|v| v.last().cloned()))
    }

    pub fn type_info(&self, kind: &str) -> Option<MonitorTypeInfo> {
        self.monitor_types
            .with(|t| t.iter().find(|t| t.id == kind).cloned())
    }
}

/// Load the REST snapshot and open the live socket once per login.
pub fn ensure_loaded() {
    if STARTED.with(|s| s.replace(true)) {
        return;
    }
    leptos::task::spawn_local(async {
        reload().await;
        crate::ws::start();
    });
}

/// Fetch every snapshot the shared state holds. Errors are shown as toasts.
pub async fn reload() {
    RELOADING.with(|r| r.set(r.get() + 1));
    install_snapshot().await;
    let done = RELOADING.with(|r| {
        r.set(r.get().saturating_sub(1));
        r.get() == 0
    });
    if done {
        for ev in BUFFER.with(|b| std::mem::take(&mut *b.borrow_mut())) {
            apply(ev);
        }
    }
}

async fn install_snapshot() {
    let s = app();
    // Enough for the list bars; the detail page loads its monitor's full beats.
    let beats_url = format!("/api/heartbeats/latest?limit={SNAPSHOT_BEATS}&compact=true");
    let (monitors, beats, uptime, types, providers) = futures::join!(
        api::get::<Vec<Monitor>>("/api/monitors"),
        api::get::<HashMap<String, Vec<Heartbeat>>>(&beats_url),
        api::get::<Vec<UptimeSummary>>("/api/uptime"),
        api::get::<Vec<MonitorTypeInfo>>("/api/monitor-types"),
        api::get::<Vec<ProviderInfo>>("/api/notification-providers"),
    );
    let (settings, info, tags, notifications) = futures::join!(
        api::get::<JsonMap>("/api/settings"),
        api::get::<ServerInfo>("/api/server-info"),
        api::get::<Vec<Tag>>("/api/tags"),
        api::get::<Vec<Notification>>("/api/notifications"),
    );
    let report =
        |what: &str, e: String| crate::components::toast::toast_error(format!("/api/{what}: {e}"));
    match monitors {
        Ok(v) => s.monitors.set(v.into_iter().map(|m| (m.id, m)).collect()),
        Err(e) => report("monitors", e),
    }
    match beats {
        Ok(v) => s.heartbeats.update(|old| {
            *old = v
                .into_iter()
                .filter_map(|(k, mut b)| {
                    let id: i64 = k.parse().ok()?;
                    // The compact form leaves the monitor id to the map key.
                    b.iter_mut().for_each(|hb| hb.monitor_id = id);
                    Some((id, merge_snapshot(old.remove(&id).unwrap_or_default(), b)))
                })
                .collect();
        }),
        Err(e) => report("heartbeats/latest", e),
    }
    s.status_rev.update(|r| *r += 1);
    match uptime {
        Ok(v) => s
            .uptime
            .set(v.into_iter().map(|u| (u.monitor_id, u)).collect()),
        Err(e) => report("uptime", e),
    }
    match types {
        Ok(v) => s.monitor_types.set(v),
        Err(e) => report("monitor-types", e),
    }
    match providers {
        Ok(v) => s.providers.set(v),
        Err(e) => report("notification-providers", e),
    }
    match settings {
        Ok(v) => s.settings.set(v),
        Err(e) => report("settings", e),
    }
    match info {
        Ok(v) => s.server_info.set(Some(v)),
        Err(e) => report("server-info", e),
    }
    match tags {
        Ok(v) => s.tags.set(v),
        Err(e) => report("tags", e),
    }
    match notifications {
        Ok(v) => s.notifications.set(v),
        Err(e) => report("notifications", e),
    }
    s.loaded.set(true);
}

pub async fn reload_notifications() {
    if let Ok(v) = api::get::<Vec<Notification>>("/api/notifications").await {
        app().notifications.set(v);
    }
}

/// Apply one live event to the state.
pub fn apply(ev: LiveEvent) {
    if RELOADING.with(|r| r.get() > 0) && !matches!(ev, LiveEvent::LoggedOut) {
        BUFFER.with(|b| b.borrow_mut().push(ev));
        return;
    }
    let s = app();
    match ev {
        LiveEvent::Heartbeat(hb) => {
            if hb.important {
                // Upstream socket.js: toast every state change of a known monitor.
                if let Some(name) = s
                    .monitors
                    .with_untracked(|m| m.get(&hb.monitor_id).map(|m| m.name.clone()))
                {
                    use crate::components::toast::{toast_error, toast_info, toast_success};
                    match hb.status {
                        ruptime_core::Status::Down => {
                            toast_error(format!("[{name}] [DOWN] {}", hb.msg))
                        }
                        ruptime_core::Status::Up => {
                            toast_success(format!("[{name}] [Up] {}", hb.msg))
                        }
                        _ => toast_info(format!("[{name}] {}", hb.msg)),
                    }
                }
                s.important_live.update(|v| v.push(hb.clone()));
            }
            let before = s.heartbeats.with_untracked(|h| {
                h.get(&hb.monitor_id)
                    .and_then(|v| v.last())
                    .map(|b| b.status)
            });
            let changed = before != Some(hb.status);
            s.heartbeats
                .update(|h| push_beat(h.entry(hb.monitor_id).or_default(), hb));
            if changed {
                s.status_rev.update(|r| *r += 1);
            }
        }
        LiveEvent::MonitorChanged(m) => s.monitors.update(|ms| {
            ms.insert(m.id, m);
        }),
        LiveEvent::MonitorDeleted { id } => {
            s.monitors.update(|m| {
                m.remove(&id);
            });
            s.heartbeats.update(|h| {
                h.remove(&id);
            });
            s.uptime.update(|u| {
                u.remove(&id);
            });
        }
        LiveEvent::Uptime(u) => s.uptime.update(|m| {
            m.insert(u.monitor_id, u);
        }),
        LiveEvent::MaintenanceChanged => s.maintenance_rev.update(|r| *r += 1),
        LiveEvent::NotificationsChanged => leptos::task::spawn_local(reload_notifications()),
        LiveEvent::LoggedOut => go_login(),
    }
}

pub(crate) fn push_beat(list: &mut Vec<Heartbeat>, hb: Heartbeat) {
    // Replayed events may already be part of the snapshot.
    if hb.id != 0 && list.iter().rev().take(MAX_BEATS).any(|b| b.id == hb.id) {
        return;
    }
    list.push(hb);
    if list.len() > MAX_BEATS {
        let extra = list.len() - MAX_BEATS;
        list.drain(..extra);
    }
}

/// Keeps beats already loaded (a detail page's longer history) when a snapshot is installed again
/// (reconnect): appends the snapshot's newer beats, or takes the snapshot when there is a gap.
pub(crate) fn merge_snapshot(mut have: Vec<Heartbeat>, snap: Vec<Heartbeat>) -> Vec<Heartbeat> {
    let last = have.last().map_or(0, |b| b.id);
    if have.is_empty() || snap.first().is_some_and(|b| b.id > last) {
        return snap; // nothing loaded, or beats missing between the two
    }
    for b in snap.into_iter().filter(|b| b.id > last) {
        push_beat(&mut have, b);
    }
    have
}

/// Ids of every monitor below `id` in the group tree.
pub fn descendants(monitors: &BTreeMap<i64, Monitor>, id: i64) -> Vec<i64> {
    let mut out = vec![];
    let mut todo = vec![id];
    // `out.len() < monitors.len()` ends the walk even if the data holds a parent cycle.
    while let Some(p) = todo.pop() {
        for m in monitors.values().filter(|m| m.parent_id == Some(p)) {
            if out.len() < monitors.len() && !out.contains(&m.id) {
                out.push(m.id);
                todo.push(m.id);
            }
        }
    }
    out
}

/// DELETE a monitor (a group optionally with everything below it) and drop it from the local state.
pub async fn delete_monitor(id: i64, delete_children: bool) -> Result<(), String> {
    let s = app();
    let gone = if delete_children {
        s.monitors.with_untracked(|m| descendants(m, id))
    } else {
        vec![]
    };
    let query = if delete_children {
        "?delete_children=true"
    } else {
        ""
    };
    api::delete(&format!("/api/monitors/{id}{query}")).await?;
    for id in gone.into_iter().chain([id]) {
        apply(LiveEvent::MonitorDeleted { id });
    }
    Ok(())
}

/// Public base URL for links shown to the user: the "Primary Base URL" setting, else this page's origin.
pub fn base_url() -> String {
    app()
        .server_info
        .with_untracked(|i| i.as_ref().and_then(|i| i.primary_base_url.clone()))
        .filter(|u| !u.is_empty())
        .or_else(|| web_sys::window().and_then(|w| w.location().origin().ok()))
        .unwrap_or_default()
        .trim_end_matches('/')
        .to_string()
}

/// Copy `text` to the clipboard and say so.
pub fn copy_text(text: &str) {
    if let Some(w) = web_sys::window() {
        let _ = w.navigator().clipboard().write_text(text);
        crate::components::toast::toast_success(crate::i18n::t("Copied to clipboard!"));
    }
}

/// Forget the session state and hard-navigate to /login (closes the socket too).
pub fn go_login() {
    STARTED.with(|s| s.set(false));
    if let Some(w) = web_sys::window() {
        let _ = w.location().set_href("/login");
    }
}

pub async fn logout() {
    let _ = api::post::<_, ()>("/api/auth/logout", &()).await;
    go_login();
}

/// Upstream initServerTimezone, sent after every login: the server adopts the browser's zone once, if it has none.
pub async fn init_server_timezone() {
    let tz = crate::components::admin::common::guess_timezone();
    let _ = api::post::<_, ()>(
        "/api/server-timezone/init",
        &serde_json::json!({ "timezone": tz }),
    )
    .await;
}

/// Display name of the signed-in user (None when auth is disabled).
pub fn me() -> Option<Me> {
    app().auth.with(|a| a.as_ref().and_then(|a| a.me.clone()))
}

// ---------- localStorage helpers ----------

fn storage() -> Option<web_sys::Storage> {
    web_sys::window().and_then(|w| w.local_storage().ok().flatten())
}

pub fn local_get(key: &str) -> Option<String> {
    storage().and_then(|s| s.get_item(key).ok().flatten())
}

pub fn local_set(key: &str, value: &str) {
    if let Some(s) = storage() {
        let _ = s.set_item(key, value);
    }
}

// ---------- theme ----------

/// Current theme choice: "auto" | "light" | "dark" (localStorage `theme`, as upstream).
pub fn theme() -> String {
    local_get("theme").unwrap_or_else(|| "auto".into())
}

/// Store and apply a theme choice. "auto" follows the system via CSS `prefers-color-scheme`.
pub fn set_theme(choice: &str) {
    local_set("theme", choice);
    apply_theme();
}

pub fn apply_theme() {
    let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element())
    else {
        return;
    };
    match theme().as_str() {
        t @ ("light" | "dark") => {
            let _ = el.set_attribute("data-theme", t);
        }
        _ => {
            let _ = el.remove_attribute("data-theme");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_keeps_longer_history() {
        let beats = |r: std::ops::Range<i64>| {
            r.map(|id| Heartbeat {
                id,
                ..Default::default()
            })
            .collect::<Vec<_>>()
        };
        let ids = |v: Vec<Heartbeat>| v.iter().map(|b| b.id).collect::<Vec<_>>();
        // Detail page loaded 1..=100; the reconnect snapshot has 71..=105: keep all, add 101..=105.
        let merged = merge_snapshot(beats(1..101), beats(71..106));
        assert_eq!(ids(merged), (6..106).collect::<Vec<_>>());
        // A gap (snapshot starts after what is loaded): take the snapshot.
        assert_eq!(
            ids(merge_snapshot(beats(1..11), beats(50..60))),
            (50..60).collect::<Vec<_>>()
        );
        assert_eq!(ids(merge_snapshot(vec![], beats(1..4))), [1, 2, 3]);
    }

    #[test]
    fn beats_are_capped() {
        let mut v = Vec::new();
        for i in 0..(MAX_BEATS as i64 + 5) {
            push_beat(
                &mut v,
                Heartbeat {
                    id: i,
                    ..Default::default()
                },
            );
        }
        assert_eq!(v.len(), MAX_BEATS);
        assert_eq!(v.first().map(|b| b.id), Some(5));
        let last = v.last().cloned().unwrap_or_default();
        push_beat(&mut v, last);
        assert_eq!(v.len(), MAX_BEATS);
    }

    #[test]
    fn descendants_of_a_group() {
        let mon = |id, parent_id| Monitor {
            id,
            parent_id,
            ..Default::default()
        };
        let ms: BTreeMap<i64, Monitor> = [
            mon(1, None),
            mon(2, Some(1)),
            mon(3, Some(2)),
            mon(4, None),
            // cycle 5 <-> 6 must not hang
            mon(5, Some(6)),
            mon(6, Some(5)),
        ]
        .into_iter()
        .map(|m| (m.id, m))
        .collect();
        let mut d = descendants(&ms, 1);
        d.sort_unstable();
        assert_eq!(d, vec![2, 3]);
        assert!(descendants(&ms, 4).is_empty());
        assert_eq!(descendants(&ms, 5).len(), 2);
    }
}
