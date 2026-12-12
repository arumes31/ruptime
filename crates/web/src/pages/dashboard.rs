//! Dashboard home: quick stats and important events (upstream Dashboard.vue + DashboardHome.vue). OWNER: web-core agent.
use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use leptos::prelude::*;
use leptos_router::components::A;
use ruptime_core::{Heartbeat, Monitor, Page, Status};
use serde::Deserialize;

use crate::components::confirm::confirm;
use crate::components::events_table::{EventsTable, PER_PAGE, Pager};
use crate::components::icons::Icon;
use crate::components::layout::Layout;
use crate::components::monitor_list::MonitorList;
use crate::components::toast::toast_error;
use crate::i18n::{t, tn};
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

/// GET /api/dashboard/insights.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Insights {
    pub status_hour_ago: HourAgo,
    pub flapping: Vec<Flap>,
    pub domains: Vec<DomainSoon>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct HourAgo {
    pub up: i64,
    pub down: i64,
    pub pending: i64,
    pub maintenance: i64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Flap {
    pub monitor_id: i64,
    pub changes: i64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct DomainSoon {
    pub domain: String,
    pub expires_on: Option<DateTime<Utc>>,
    pub days_remaining: i64,
    pub monitor_ids: Vec<i64>,
}

/// Query string of the events table filters (status numbers, group, hours; 0 = all time).
pub fn events_query(status: &[i16], group: Option<i64>, hours: i64) -> String {
    let mut q = String::new();
    if !status.is_empty() {
        let list: Vec<String> = status.iter().map(i16::to_string).collect();
        q.push_str(&format!("&status={}", list.join(",")));
    }
    if let Some(g) = group {
        q.push_str(&format!("&group={g}"));
    }
    if hours > 0 {
        q.push_str(&format!("&hours={hours}"));
    }
    q
}

/// "▲3" / "▼2" for a change since an hour ago; `None` when unchanged.
pub fn trend_label(now: usize, before: i64) -> Option<(i64, String)> {
    let d = now as i64 - before;
    (d != 0).then(|| {
        (
            d,
            format!("{}{}", if d > 0 { "\u{25b2}" } else { "\u{25bc}" }, d.abs()),
        )
    })
}

#[component]
fn DashboardHome() -> impl IntoView {
    let s = state::app();
    let page = RwSignal::new(1usize);
    let reload = RwSignal::new(0u32);
    let ev_status = RwSignal::new(Vec::<i16>::new());
    let ev_group = RwSignal::new(None::<i64>);
    let ev_hours = RwSignal::new(0i64);
    // Refetches on page or filter change and after clearing; new important beats refresh only the
    // first page, so a later page keeps its place while events stream in.
    // Stale responses are dropped by LocalResource (only the latest run is applied).
    let events = LocalResource::new(move || {
        let p = page.get();
        reload.track();
        if p == 1 {
            s.important_live.with(Vec::len);
        }
        let filters = events_query(&ev_status.get(), ev_group.get(), ev_hours.get());
        async move {
            api::get::<Page<Heartbeat>>(&format!(
                "/api/important-heartbeats?page={p}&per_page={PER_PAGE}{filters}"
            ))
            .await
        }
    });
    let insights_tick = RwSignal::new(0u32);
    if let Ok(h) = set_interval_with_handle(
        move || insights_tick.update(|t| *t += 1),
        std::time::Duration::from_secs(60),
    ) {
        on_cleanup(move || h.clear());
    }
    let insights = LocalResource::new(move || {
        insights_tick.track();
        async move { api::get::<Insights>("/api/dashboard/insights").await.ok() }
    });
    // A failed request says so instead of showing "nothing found".
    let insights_failed = Signal::derive(move || matches!(insights.get(), Some(None)));
    let insights = Signal::derive(move || insights.get().flatten());
    let name = move |id: i64| {
        s.monitors.with(|m| {
            m.get(&id)
                .map(|m| m.name.clone())
                .unwrap_or_else(|| format!("#{id}"))
        })
    };
    let certs = Memo::new(move |_| {
        let mut v: Vec<(i64, i64)> = s.uptime.with(|u| {
            u.values()
                .filter_map(|x| {
                    x.cert_expiry_days
                        .filter(|d| *d <= 30)
                        .map(|d| (x.monitor_id, d))
                })
                .collect()
        });
        v.sort_by_key(|x| (x.1, x.0));
        v.truncate(10);
        v
    });
    let groups = Memo::new(move |_| {
        s.monitors.with(|m| {
            let mut g: Vec<(i64, String)> = m
                .values()
                .filter(|m| m.kind == "group")
                .map(|m| (m.id, m.name.clone()))
                .collect();
            g.sort_by_cached_key(|x| x.1.to_lowercase());
            g
        })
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

    // `before`: the hour-ago count to show a trend against; `rise_is_bad` colours a rise red.
    let stat = move |label: &'static str,
                     field: fn(&Stats) -> usize,
                     class: &'static str,
                     before: Option<fn(&HourAgo) -> i64>,
                     rise_is_bad: bool| {
        let value = move || field(&st.get());
        let trend = move || {
            let b = before?;
            let (d, text) = insights
                .with(|i| i.as_ref().map(|i| b(&i.status_hour_ago)))
                .and_then(|then| trend_label(value(), then))?;
            let bad = (d > 0) == rise_is_bad;
            Some(view! {
                <small class=if bad { "trend text-danger" } else { "trend text-primary" } title=t("sinceHourAgo")>{text}</small>
            })
        };
        view! {
            <div class="stat">
                <h3>{move || t(label)}</h3>
                <span class=move || format!("num {}", if value() > 0 { class } else { "text-secondary" })>{move || value()}</span>
                {trend}
            </div>
        }
    };
    let widget_list = |items: Vec<(i64, String, String, &'static str)>, empty: &'static str| {
        if items.is_empty() {
            return view! { <p class="text-muted small mb-0">{t(empty)}</p> }.into_any();
        }
        view! {
            <ul class="widget-list">
                {items.into_iter().map(|(id, label, value, class)| view! {
                    <li>
                        <A href=format!("/dashboard/{id}")>{label}</A>
                        <span class=format!("badge rounded-pill {class}")>{value}</span>
                    </li>
                }).collect::<Vec<_>>()}
            </ul>
        }
        .into_any()
    };

    view! {
        <div class="dashboard-home">
            <div class="shadow-box big-padding text-center mb-4">
                <div class="quick-stats">
                    {stat("Up", |s| s.up, "text-primary", Some(|h| h.up), false)}
                    {stat("Down", |s| s.down, "text-danger", Some(|h| h.down), true)}
                    {stat("Maintenance", |s| s.maintenance, "text-maintenance", Some(|h| h.maintenance), true)}
                    {stat("Unknown", |s| s.unknown, "text-secondary", None, true)}
                    {stat("pauseDashboardHome", |s| s.pause, "text-secondary", None, true)}
                </div>
            </div>
            <div class="widgets mb-4">
                <div class="shadow-box widget">
                    <h4>{move || t("flappingMonitors")}</h4>
                    {move || widget_list(
                        insights.get().map(|i| i.flapping).unwrap_or_default().into_iter()
                            .map(|f| (f.monitor_id, name(f.monitor_id), tn("changesCount", f.changes), "bg-warning"))
                            .collect(),
                        if insights_failed.get() { "insightsUnavailable" } else { "noFlapping" },
                    )}
                </div>
                <div class="shadow-box widget">
                    <h4>{move || t("certsExpiring")}</h4>
                    {move || widget_list(
                        certs.get().into_iter()
                            .map(|(id, d)| (id, name(id), tn("days", d), if d <= 7 { "bg-danger" } else { "bg-warning" }))
                            .collect(),
                        "noCertsExpiring",
                    )}
                </div>
                <div class="shadow-box widget">
                    <h4>{move || t("domainsExpiring")}</h4>
                    {move || widget_list(
                        insights.get().map(|i| i.domains).unwrap_or_default().into_iter()
                            .filter_map(|d| {
                                let id = *d.monitor_ids.first()?;
                                let class = if d.days_remaining <= 14 { "bg-danger" } else { "bg-warning" };
                                Some((id, d.domain, tn("days", d.days_remaining), class))
                            })
                            .collect(),
                        if insights_failed.get() { "insightsUnavailable" } else { "noDomainsExpiring" },
                    )}
                </div>
            </div>
            <div class="shadow-box table-wrapper">
                <div class="events-toolbar mb-3">
                    <div class="events-filters">
                        {[(0i16, "Down"), (1, "Up"), (2, "Pending"), (3, "statusMaintenance")].into_iter().map(|(st, label)| view! {
                            <button type="button" class="chip" class:on=move || ev_status.with(|v| v.contains(&st))
                                on:click=move |_| {
                                    ev_status.update(|v| if let Some(i) = v.iter().position(|x| *x == st) { v.remove(i); } else { v.push(st); });
                                    page.set(1);
                                }>
                                {move || t(label)}
                            </button>
                        }).collect::<Vec<_>>()}
                        <select class="form-select form-select-sm" aria-label=move || t("Group")
                            on:change=move |e| { ev_group.set(event_target_value(&e).parse().ok()); page.set(1); }>
                            <option value="">{move || t("allGroups")}</option>
                            {move || groups.get().into_iter().map(|(id, n)| view! { <option value=id.to_string()>{n}</option> }).collect::<Vec<_>>()}
                        </select>
                        <select class="form-select form-select-sm" aria-label=move || t("Period")
                            on:change=move |e| { ev_hours.set(event_target_value(&e).parse().unwrap_or(0)); page.set(1); }>
                            <option value="0">{move || t("allTime")}</option>
                            <option value="1">"1h"</option>
                            <option value="24">"24h"</option>
                            <option value="168">"7d"</option>
                        </select>
                    </div>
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
    fn events_filters_and_trends() {
        assert_eq!(events_query(&[], None, 0), "");
        assert_eq!(
            events_query(&[0, 2], Some(5), 24),
            "&status=0,2&group=5&hours=24"
        );
        assert_eq!(trend_label(23, 18), Some((5, "\u{25b2}5".into())));
        assert_eq!(trend_label(3, 5), Some((-2, "\u{25bc}2".into())));
        assert_eq!(trend_label(4, 4), None);
    }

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
