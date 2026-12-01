//! Left-hand monitor list: search, filters, group tree, bulk actions (upstream MonitorList*.vue).
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use leptos::prelude::*;
use leptos_router::components::A;
use leptos_router::hooks::use_location;
use ruptime_core::{Monitor, Status};

use super::confirm::confirm;
use super::heartbeat_bar::HeartbeatBar;
use super::icons::Icon;
use super::tags::TagBadge;
use super::toast::{toast_error, toast_success};
use super::uptime::Uptime;
use crate::i18n::{t, tn};
use crate::{api, state};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Filter {
    pub search: String,
    /// Empty = any. Paused monitors have no status and never match a status filter (as upstream).
    pub status: Vec<Status>,
    /// Empty = any; `true` = running, `false` = paused.
    pub active: Vec<bool>,
    /// Empty = any; otherwise monitor must carry one of these tag ids.
    pub tags: Vec<i64>,
}

impl Filter {
    pub fn is_empty(&self) -> bool {
        self.status.is_empty() && self.active.is_empty() && self.tags.is_empty()
    }
}

/// Upstream sortFunc: active first, then weight descending, then name.
pub fn sort_cmp(a: &Monitor, b: &Monitor) -> Ordering {
    b.active
        .cmp(&a.active)
        .then(b.weight.cmp(&a.weight))
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
}

/// Upstream filterFunc for one monitor (group pass-through is handled by `visible`).
/// `last` is only called when a status filter is set, so the list doesn't re-render on every beat.
pub fn matches(m: &Monitor, last: &dyn Fn(i64) -> Option<Status>, f: &Filter) -> bool {
    let q = f.search.to_lowercase();
    let search = q.is_empty()
        || m.name.to_lowercase().contains(&q)
        || m.tags
            .iter()
            .any(|t| t.name.to_lowercase().contains(&q) || t.value.to_lowercase().contains(&q));
    let status =
        f.status.is_empty() || (m.active && last(m.id).is_some_and(|s| f.status.contains(&s)));
    let active = f.active.is_empty() || f.active.contains(&m.active);
    let tags = f.tags.is_empty() || m.tags.iter().any(|t| f.tags.contains(&t.tag_id));
    search && status && active && tags
}

pub type Children = HashMap<Option<i64>, Vec<Monitor>>;

/// Group monitors by parent; orphans (unknown parent) go to the root.
pub fn children_by_parent(monitors: &BTreeMap<i64, Monitor>) -> Children {
    let mut map: Children = HashMap::new();
    for m in monitors.values() {
        let parent = m.parent_id.filter(|p| monitors.contains_key(p));
        map.entry(parent).or_default().push(m.clone());
    }
    for v in map.values_mut() {
        v.sort_by(sort_cmp);
    }
    map
}

/// A monitor is shown if it matches, or it is a group with a visible descendant.
pub fn visible(
    m: &Monitor,
    kids: &Children,
    last: &dyn Fn(i64) -> Option<Status>,
    f: &Filter,
) -> bool {
    matches(m, last, f)
        || (m.kind == "group"
            && kids
                .get(&Some(m.id))
                .is_some_and(|c| c.iter().any(|c| visible(c, kids, last, f))))
}

fn load_collapsed() -> HashSet<i64> {
    // Upstream stores {"monitor_<id>": true} in localStorage "monitorCollapsed".
    state::local_get("monitorCollapsed")
        .and_then(|s| serde_json::from_str::<HashMap<String, bool>>(&s).ok())
        .map(|m| {
            m.into_iter()
                .filter(|(_, v)| *v)
                .filter_map(|(k, _)| k.strip_prefix("monitor_")?.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

fn save_collapsed(c: &HashSet<i64>) {
    let m: HashMap<String, bool> = c.iter().map(|id| (format!("monitor_{id}"), true)).collect();
    state::local_set(
        "monitorCollapsed",
        &serde_json::to_string(&m).unwrap_or_default(),
    );
}

#[derive(Clone, Copy)]
struct ListCtx {
    filter: RwSignal<Filter>,
    collapsed: RwSignal<HashSet<i64>>,
    select_mode: RwSignal<bool>,
    selected: RwSignal<HashSet<i64>>,
    show_filter: RwSignal<bool>,
}

thread_local! {
    // Global so search, filters and selection survive route changes (the list remounts per route).
    static LIST: ListCtx = ListCtx {
        filter: RwSignal::new(Filter::default()),
        collapsed: RwSignal::new(load_collapsed()),
        select_mode: RwSignal::new(false),
        selected: RwSignal::new(HashSet::new()),
        show_filter: RwSignal::new(false),
    };
}

/// Called from main() before mount so the list signals have no owner.
pub(crate) fn init() {
    LIST.with(|_| ());
}

fn item(
    m: Monitor,
    depth: usize,
    kids: StoredValue<Children>,
    ctx: ListCtx,
    current: Memo<Option<i64>>,
) -> AnyView {
    let s = state::app();
    let id = m.id;
    let is_group = m.kind == "group";
    // Memos so only the monitor whose data changed re-renders.
    let beats = Memo::new(move |_| {
        s.heartbeats
            .with(|h| h.get(&id).cloned().unwrap_or_default())
    });
    let last_status = Memo::new(move |_| beats.with(|b| b.last().map(|b| b.status)));
    let uptime = Memo::new(move |_| s.uptime.with(|u| u.get(&id).map(|u| u.uptime_24h)));
    let child_rows = move || {
        if !is_group || ctx.collapsed.with(|c| c.contains(&id)) {
            return Vec::new();
        }
        let f = ctx.filter.get();
        let last = |mid: i64| s.last_beat(mid).map(|b| b.status);
        kids.with_value(|k| {
            k.get(&Some(id))
                .map(|c| {
                    c.iter()
                        .filter(|c| visible(c, k, &last, &f))
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
        .into_iter()
        .map(|c| item(c, depth + 1, kids, ctx, current))
        .collect::<Vec<_>>()
    };
    let href = format!("/dashboard/{id}");
    // Appearance setting (upstream heartbeatBarTheme): "normal" = bar beside the name, "bottom" = below, "none" = hidden.
    let bar_theme = state::local_get("heartbeatBarTheme").unwrap_or_else(|| "normal".into());
    let link_class = if bar_theme == "normal" {
        "monitor-link bar-normal"
    } else {
        "monitor-link"
    };
    let show_bar = bar_theme != "none";
    let aria = m.name.clone();
    view! {
        <div class="monitor-item-wrap">
            <div class="monitor-item" class:active=move || current.get() == Some(id) class:disabled=!m.active
                style=format!("padding-left:{}px", 8 + depth * 20)>
                <Show when=move || ctx.select_mode.get()>
                    <input type="checkbox" class="form-check-input" aria-label=aria.clone()
                        prop:checked=move || ctx.selected.with(|s| s.contains(&id))
                        on:change=move |e| {
                            let on = event_target_checked(&e);
                            ctx.selected.update(|s| { if on { s.insert(id); } else { s.remove(&id); } });
                        }/>
                </Show>
                {is_group.then(|| view! {
                    <button type="button" class="btn-icon collapse-btn"
                        title=move || if ctx.collapsed.with(|c| c.contains(&id)) { t("Expand") } else { t("Collapse") }
                        on:click=move |_| ctx.collapsed.update(|c| { if !c.remove(&id) { c.insert(id); } save_collapsed(c); })>
                        {move || view! { <Icon name=if ctx.collapsed.with(|c| c.contains(&id)) { "chevron-right" } else { "chevron-down" }/> }}
                    </button>
                })}
                <A href=href attr:class=link_class>
                    <div class="monitor-row">
                        <Uptime value=uptime status=last_status title=Signal::derive(move || tn("hours", 24))/>
                        <span class="monitor-name">{m.name.clone()}</span>
                    </div>
                    {(!m.tags.is_empty()).then(|| view! {
                        <div class="tags">
                            {m.tags.iter().map(|tg| view! { <TagBadge name=tg.name.clone() color=tg.color.clone() value=tg.value.clone()/> }).collect::<Vec<_>>()}
                        </div>
                    })}
                    {show_bar.then(|| view! { <HeartbeatBar small=true beats=beats/> })}
                </A>
            </div>
            {child_rows}
        </div>
    }
    .into_any()
}

fn toggle<T: PartialEq + Clone>(v: &mut Vec<T>, x: T) {
    if let Some(i) = v.iter().position(|y| *y == x) {
        v.remove(i);
    } else {
        v.push(x);
    }
}

async fn bulk(ids: Vec<i64>, action: &str) {
    let mut failed = 0;
    for id in &ids {
        let r = if action == "delete" {
            api::delete(&format!("/api/monitors/{id}")).await
        } else {
            api::post::<_, ()>(&format!("/api/monitors/{id}/{action}"), &()).await
        };
        if let Err(e) = r {
            failed += 1;
            toast_error(e);
        } else if action == "delete" {
            state::apply(ruptime_core::LiveEvent::MonitorDeleted { id: *id });
        } else {
            state::app().monitors.update(|m| {
                if let Some(m) = m.get_mut(id) {
                    m.active = action == "resume";
                }
            });
        }
    }
    if failed == 0 {
        toast_success(t("Saved."));
    }
}

#[component]
pub fn MonitorList() -> impl IntoView {
    let s = state::app();
    let location = use_location();
    let current = Memo::new(move |_| {
        location.pathname.with(|p| {
            p.strip_prefix("/dashboard/")
                .and_then(|id| id.parse::<i64>().ok())
        })
    });
    let ctx = LIST.with(|l| *l);
    let show_filter = ctx.show_filter;
    let busy = RwSignal::new(false);

    let rows = move || {
        let kids = s.monitors.with(children_by_parent);
        let f = ctx.filter.get();
        let last = |id: i64| s.last_beat(id).map(|b| b.status);
        let roots: Vec<Monitor> = kids
            .get(&None)
            .map(|r| {
                r.iter()
                    .filter(|m| visible(m, &kids, &last, &f))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        let kids = StoredValue::new(kids);
        roots
            .into_iter()
            .map(|m| item(m, 0, kids, ctx, current))
            .collect::<Vec<_>>()
    };

    let run_bulk = move |action: &'static str| {
        let ids: Vec<i64> = ctx.selected.get_untracked().into_iter().collect();
        leptos::task::spawn_local(async move {
            let msg = match action {
                "pause" => Some(t("pauseMonitorMsg")),
                "delete" => Some(t("deleteMonitorsMsg")),
                _ => None,
            };
            if let Some(msg) = msg
                && !confirm(msg).await
            {
                return;
            }
            busy.set(true);
            bulk(ids, action).await;
            busy.set(false);
            ctx.selected.set(HashSet::new());
            ctx.select_mode.set(false);
        });
    };

    let status_opts = [
        (Status::Up, "Up"),
        (Status::Down, "Down"),
        (Status::Pending, "Pending"),
        (Status::Maintenance, "statusMaintenance"),
    ];

    view! {
        <div class="shadow-box monitor-list-box">
            <div class="list-header">
                <div class="filter-row">
                    <div class="search-wrapper">
                        <input class="form-control search-input" autocomplete="off" placeholder=move || t("Search...")
                            aria-label=move || t("Search monitored sites")
                            prop:value=move || ctx.filter.with(|f| f.search.clone())
                            on:input=move |e| ctx.filter.update(|f| f.search = event_target_value(&e))/>
                        <Show when=move || ctx.filter.with(|f| !f.search.is_empty())>
                            <button type="button" class="btn-icon search-clear" title=move || t("Clear")
                                on:click=move |_| ctx.filter.update(|f| f.search.clear())><Icon name="x"/></button>
                        </Show>
                    </div>
                    <input type="checkbox" class="form-check-input"
                        title=move || t("selectAllMonitorsAria") aria-label=move || t("selectAllMonitorsAria")
                        prop:checked=move || ctx.select_mode.get() && !ctx.selected.with(HashSet::is_empty)
                        on:change=move |e| {
                            if event_target_checked(&e) {
                                ctx.select_mode.set(true);
                                ctx.selected.set(s.monitors.with_untracked(|m| m.keys().copied().collect()));
                            } else {
                                ctx.selected.set(HashSet::new());
                            }
                        }/>
                    <button type="button" class="btn-icon" class:filter-active=move || ctx.filter.with(|f| !f.is_empty())
                        title=move || t("Filter") on:click=move |_| show_filter.update(|v| *v = !*v)>
                        <Icon name="filter"/>
                    </button>
                </div>
                <Show when=move || show_filter.get()>
                    <div class="filter-panel">
                        <div class="filter-group">
                            <strong>{move || t("Status")}</strong>
                            {status_opts.iter().map(|(st, label)| {
                                let st = *st;
                                view! {
                                    <label class="form-check">
                                        <input type="checkbox" class="form-check-input"
                                            prop:checked=move || ctx.filter.with(|f| f.status.contains(&st))
                                            on:change=move |_| ctx.filter.update(|f| toggle(&mut f.status, st))/>
                                        " "{t(label)}
                                    </label>
                                }
                            }).collect::<Vec<_>>()}
                        </div>
                        <div class="filter-group">
                            <strong>{move || t("Active")}</strong>
                            {[(true, "Running"), (false, "filterActivePaused")].into_iter().map(|(a, label)| view! {
                                <label class="form-check">
                                    <input type="checkbox" class="form-check-input"
                                        prop:checked=move || ctx.filter.with(|f| f.active.contains(&a))
                                        on:change=move |_| ctx.filter.update(|f| toggle(&mut f.active, a))/>
                                    " "{t(label)}
                                </label>
                            }).collect::<Vec<_>>()}
                        </div>
                        <div class="filter-group">
                            <strong>{move || t("Tags")}</strong>
                            {move || s.tags.get().into_iter().map(|tag| {
                                let id = tag.id;
                                view! {
                                    <label class="form-check">
                                        <input type="checkbox" class="form-check-input"
                                            prop:checked=move || ctx.filter.with(|f| f.tags.contains(&id))
                                            on:change=move |_| ctx.filter.update(|f| toggle(&mut f.tags, id))/>
                                        " "<TagBadge name=tag.name.clone() color=tag.color.clone()/>
                                    </label>
                                }
                            }).collect::<Vec<_>>()}
                        </div>
                        <div class="btn-row">
                            <button type="button" class="btn btn-sm btn-outline"
                                on:click=move |_| ctx.filter.update(|f| { let q = std::mem::take(&mut f.search); *f = Filter { search: q, ..Default::default() }; })>
                                {move || t("Clear")}
                            </button>
                            <button type="button" class="btn btn-sm btn-outline"
                                on:click=move |_| ctx.collapsed.update(|c| {
                                    if c.is_empty() {
                                        *c = s.monitors.with_untracked(|m| m.values().filter(|m| m.kind == "group").map(|m| m.id).collect());
                                    } else {
                                        c.clear();
                                    }
                                    save_collapsed(c);
                                })>
                                {move || if ctx.collapsed.with(HashSet::is_empty) { t("Collapse All") } else { t("Expand All") }}
                            </button>
                        </div>
                    </div>
                </Show>
                <Show when=move || ctx.select_mode.get()>
                    <div class="selection-row">
                        <button type="button" class="btn btn-sm btn-outline"
                            on:click=move |_| { ctx.select_mode.set(false); ctx.selected.set(HashSet::new()); }>{move || t("Cancel")}</button>
                        <button type="button" class="btn btn-sm btn-outline" disabled=move || busy.get() || ctx.selected.with(HashSet::is_empty)
                            on:click=move |_| run_bulk("pause")><Icon name="pause"/>" "{move || t("Pause")}</button>
                        <button type="button" class="btn btn-sm btn-outline" disabled=move || busy.get() || ctx.selected.with(HashSet::is_empty)
                            on:click=move |_| run_bulk("resume")><Icon name="play"/>" "{move || t("Resume")}</button>
                        <button type="button" class="btn btn-sm btn-outline-danger" disabled=move || busy.get() || ctx.selected.with(HashSet::is_empty)
                            on:click=move |_| run_bulk("delete")><Icon name="trash"/>" "{move || t("Delete")}</button>
                        <span class="selected-count">{move || tn("selectedMonitorCountMsg", ctx.selected.with(|s| s.len()) as i64)}</span>
                    </div>
                </Show>
            </div>
            <div class="monitor-list">
                <Show when=move || s.loaded.get() fallback=|| view! { <div class="list-loading">"…"</div> }>
                    <Show when=move || !s.monitors.with(BTreeMap::is_empty)
                        fallback=|| view! { <div class="text-center mt-3">{t("No Monitors, please")}" "<A href="/add">{t("add one")}</A></div> }>
                        {rows}
                    </Show>
                </Show>
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruptime_core::MonitorTag;

    fn mon(id: i64, name: &str, parent: Option<i64>, kind: &str, active: bool) -> Monitor {
        Monitor {
            id,
            name: name.into(),
            parent_id: parent,
            kind: kind.into(),
            active,
            ..Default::default()
        }
    }

    #[test]
    fn sort_like_upstream() {
        let mut v = [
            mon(1, "b", None, "http", true),
            mon(2, "a", None, "http", false),
            mon(3, "c", None, "http", true),
        ];
        v[2].weight = 3000;
        v.sort_by(sort_cmp);
        assert_eq!(v.iter().map(|m| m.id).collect::<Vec<_>>(), vec![3, 1, 2]);
    }

    #[test]
    fn filter_and_group_passthrough() {
        let mut ms = BTreeMap::new();
        ms.insert(1, mon(1, "Group", None, "group", true));
        let mut child = mon(2, "api", Some(1), "http", true);
        child.tags.push(MonitorTag {
            tag_id: 7,
            name: "env".into(),
            value: "prod".into(),
            ..Default::default()
        });
        ms.insert(2, child);
        ms.insert(3, mon(3, "paused", Some(99), "http", false));
        let kids = children_by_parent(&ms);
        assert_eq!(kids.get(&None).map(Vec::len), Some(2)); // orphan 3 moved to root
        let last = |id: i64| if id == 2 { Some(Status::Down) } else { None };
        let f = Filter {
            search: "prod".into(),
            ..Default::default()
        };
        assert!(visible(&ms[&1], &kids, &last, &f));
        assert!(!visible(&ms[&3], &kids, &last, &f));
        let f = Filter {
            status: vec![Status::Down],
            ..Default::default()
        };
        assert!(visible(&ms[&1], &kids, &last, &f));
        let f = Filter {
            active: vec![false],
            ..Default::default()
        };
        assert!(visible(&ms[&3], &kids, &last, &f));
        let f = Filter {
            tags: vec![8],
            ..Default::default()
        };
        assert!(!visible(&ms[&2], &kids, &last, &f));
    }
}
