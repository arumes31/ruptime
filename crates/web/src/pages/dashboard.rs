//! Dashboard home: quick stats and important events (upstream Dashboard.vue + DashboardHome.vue). OWNER: web-core agent.
use std::collections::BTreeMap;

use leptos::prelude::*;
use leptos_router::components::A;
use ruptime_core::{Heartbeat, Monitor, Page, Status};

use crate::components::confirm::confirm;
use crate::components::events_table::{EventsTable, PER_PAGE, Pager};
use crate::components::icons::Icon;
use crate::components::layout::Layout;
use crate::components::monitor_list::MonitorList;
use crate::components::toast::toast_error;
use crate::i18n::t;
use crate::{api, state};

/// Layout plus the left monitor column ("Add New Monitor" + list); `children` fill the right pane.
#[component]
pub fn DashboardShell(children: ChildrenFn) -> impl IntoView {
    let children = StoredValue::new(children);
    view! {
        <Layout>
            <div class="dashboard">
                <div class="dashboard-left">
                    <A href="/add" attr:class="btn btn-primary mb-3"><Icon name="plus"/>" "{move || t("Add New Monitor")}</A>
                    <MonitorList/>
                </div>
                <div class="dashboard-right">{children.with_value(|c| c())}</div>
            </div>
        </Layout>
    }
}

/// `/list`: the monitor list on its own (upstream router.js; "List" in the bottom navigation of small screens,
/// where the dashboard hides its list column).
#[component]
pub fn List() -> impl IntoView {
    view! {
        <Layout>
            <div class="list-page">
                <A href="/add" attr:class="btn btn-primary mb-3"><Icon name="plus"/>" "{move || t("Add New Monitor")}</A>
                <MonitorList/>
            </div>
        </Layout>
    }
}

#[derive(Debug, Default, PartialEq, Clone, Copy)]
pub struct Stats {
    pub up: usize,
    pub down: usize,
    pub maintenance: usize,
    pub pending: usize,
    pub unknown: usize,
    pub pause: usize,
}

/// Upstream `stats()`: paused monitors count as pause, monitors without beats as unknown.
pub fn stats(monitors: &BTreeMap<i64, Monitor>, last: impl Fn(i64) -> Option<Status>) -> Stats {
    let mut s = Stats::default();
    for m in monitors.values() {
        if !m.active {
            s.pause += 1;
            continue;
        }
        match last(m.id) {
            Some(Status::Up) => s.up += 1,
            Some(Status::Down) => s.down += 1,
            Some(Status::Pending) => s.pending += 1,
            Some(Status::Maintenance) => s.maintenance += 1,
            None => s.unknown += 1,
        }
    }
    s
}

#[component]
pub fn Dashboard() -> impl IntoView {
    view! { <DashboardShell><DashboardHome/></DashboardShell> }
}

#[component]
fn DashboardHome() -> impl IntoView {
    let s = state::app();
    let page = RwSignal::new(1usize);
    let reload = RwSignal::new(0u32);
    // Refetches on page change, after clearing, and when a new important beat arrives.
    // Stale responses are dropped by LocalResource (only the latest run is applied).
    let events = LocalResource::new(move || {
        let p = page.get();
        reload.track();
        s.important_live.with(Vec::len);
        async move {
            api::get::<Page<Heartbeat>>(&format!(
                "/api/important-heartbeats?page={p}&per_page={PER_PAGE}"
            ))
            .await
        }
    });
    let shown = Signal::derive(move || {
        events
            .get()
            .and_then(Result::ok)
            .map(|p| p.items)
            .unwrap_or_default()
    });
    let total = Signal::derive(move || {
        events
            .get()
            .and_then(Result::ok)
            .map(|p| p.total.max(0) as usize)
            .unwrap_or(0)
    });
    let st = Memo::new(move |_| {
        s.monitors
            .with(|m| stats(m, |id| s.last_beat(id).map(|b| b.status)))
    });
    let clearing = RwSignal::new(false);
    let clear_all = move |_| {
        leptos::task::spawn_local(async move {
            if !confirm(t("clearAllEventsMsg")).await {
                return;
            }
            clearing.set(true);
            let ids: Vec<i64> = s.monitors.with_untracked(|m| m.keys().copied().collect());
            for id in ids {
                if let Err(e) = api::delete(&format!("/api/monitors/{id}/events")).await {
                    toast_error(e);
                }
            }
            s.important_live.set(Vec::new());
            reload.update(|r| *r += 1);
            clearing.set(false);
        });
    };

    let stat = move |label: &'static str, field: fn(&Stats) -> usize, class: &'static str| {
        let value = move || field(&st.get());
        view! {
            <div class="stat">
                <h3>{move || t(label)}</h3>
                <span class=move || format!("num {}", if value() > 0 { class } else { "text-secondary" })>{move || value()}</span>
            </div>
        }
    };

    view! {
        <div class="dashboard-home">
            <div class="shadow-box big-padding text-center mb-4">
                <div class="quick-stats">
                    {stat("Up", |s| s.up, "text-primary")}
                    {stat("Down", |s| s.down, "text-danger")}
                    {stat("Maintenance", |s| s.maintenance, "text-maintenance")}
                    {stat("Unknown", |s| s.unknown, "text-secondary")}
                    {stat("pauseDashboardHome", |s| s.pause, "text-secondary")}
                </div>
            </div>
            <div class="shadow-box table-wrapper">
                <div class="mb-3 text-end">
                    <button type="button" class="btn btn-sm btn-outline-danger" disabled=move || clearing.get() on:click=clear_all>
                        {move || t("Clear All Events")}
                    </button>
                </div>
                <EventsTable beats=shown show_name=true/>
                <Pager page=page total=total/>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stats_like_upstream() {
        let mut ms = BTreeMap::new();
        for (id, active) in [(1, true), (2, true), (3, false), (4, true)] {
            ms.insert(
                id,
                Monitor {
                    id,
                    active,
                    ..Default::default()
                },
            );
        }
        let s = stats(&ms, |id| match id {
            1 => Some(Status::Up),
            2 => Some(Status::Down),
            3 => Some(Status::Up),
            _ => None,
        });
        assert_eq!(
            s,
            Stats {
                up: 1,
                down: 1,
                pause: 1,
                unknown: 1,
                ..Default::default()
            }
        );
    }
}
