//! Left-hand monitor list: search, filters, group tree, bulk actions (upstream MonitorList*.vue).
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

use leptos::prelude::*;
use leptos_router::components::A;
use leptos_router::hooks::use_location;
use ruptime_core::{Monitor, Status};

use super::confirm::{ConfirmOpts, confirm, confirm_checkbox};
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

/// Ids to show: every matching monitor plus the groups above it (upstream group pass-through).
/// `None` = no search or filter, everything is shown.
pub fn shown_ids(
    monitors: &BTreeMap<i64, Monitor>,
    last: &dyn Fn(i64) -> Option<Status>,
    f: &Filter,
) -> Option<HashSet<i64>> {
    if f.search.is_empty() && f.is_empty() {
        return None;
    }
    let mut shown = HashSet::new();
    for m in monitors.values().filter(|m| matches(m, last, f)) {
        shown.insert(m.id);
        // Walk up; stop at the root, at an already shown ancestor, or after len hops (a parent cycle).
        let mut parent = m.parent_id;
        for _ in 0..monitors.len() {
            match parent.and_then(|p| monitors.get(&p)) {
                Some(g) if shown.insert(g.id) => parent = g.parent_id,
                _ => break,
            }
        }
    }
    Some(shown)
}

/// One rendered row of the list: the group tree flattened in display order.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub m: Monitor,
    pub depth: usize,
    pub has_kids: bool,
    /// Offset from the top of the list and height, in px.
    pub top: u32,
    pub height: u32,
}

/// Row height in px for the heartbeat bar theme ("normal", "bottom", "none"), matching style.css:
/// the item (43 px, 65 with the bar below, +27 for the one-line tag row) plus .25rem padding above and below.
/// `scale`: the root font size / 16, so a larger browser font gets taller rows.
pub fn row_height(theme: &str, m: &Monitor, scale: f64) -> u32 {
    let item = if theme == "bottom" { 65 } else { 43 };
    let px = item + if m.tags.is_empty() { 0 } else { 27 } + 8;
    (f64::from(px) * scale).round() as u32
}

/// Root font size relative to the 16 px the row heights assume.
fn font_scale() -> f64 {
    web_sys::window()
        .and_then(|w| {
            let root = w.document()?.document_element()?;
            let size = w
                .get_computed_style(&root)
                .ok()??
                .get_property_value("font-size")
                .ok()?;
            size.trim_end_matches("px").parse::<f64>().ok()
        })
        .map_or(1.0, |px| (px / 16.0).max(0.5))
}

/// Changes when anything shown in a monitor's row changes, so only that row is rebuilt.
fn fingerprint(m: &Monitor) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(m).unwrap_or_default().hash(&mut h);
    h.finish()
}

/// Rows to show: depth-first from the roots, skipping collapsed groups' children and, with a filter,
/// everything not in `shown` (a hidden group has no shown children, see `shown_ids`).
pub fn flatten(
    kids: &Children,
    collapsed: &HashSet<i64>,
    shown: Option<&HashSet<i64>>,
    height: &dyn Fn(&Monitor) -> u32,
) -> Vec<Row> {
    type Ctx<'a> = (
        &'a Children,
        &'a HashSet<i64>,
        Option<&'a HashSet<i64>>,
        &'a dyn Fn(&Monitor) -> u32,
    );
    fn walk(parent: Option<i64>, depth: usize, a: Ctx, out: &mut Vec<Row>, top: &mut u32) {
        let (kids, collapsed, shown, height) = a;
        for m in kids.get(&parent).into_iter().flatten() {
            if shown.is_some_and(|s| !s.contains(&m.id)) {
                continue;
            }
            let has_kids =
                m.kind == "group" && kids.get(&Some(m.id)).is_some_and(|c| !c.is_empty());
            let h = height(m);
            out.push(Row {
                m: m.clone(),
                depth,
                has_kids,
                top: *top,
                height: h,
            });
            *top += h;
            if has_kids && !collapsed.contains(&m.id) {
                walk(Some(m.id), depth + 1, a, out, top);
            }
        }
    }
    let mut out = Vec::new();
    walk(None, 0, (kids, collapsed, shown, height), &mut out, &mut 0);
    out
}

/// Index range of `rows` that intersects the viewport `[top, top + height)`, widened by `overscan` rows.
pub fn window(rows: &[Row], top: f64, height: f64, overscan: usize) -> (usize, usize) {
    let a = rows.partition_point(|r| f64::from(r.top + r.height) <= top);
    let b = rows.partition_point(|r| f64::from(r.top) < top + height);
    (a.saturating_sub(overscan), (b + overscan).min(rows.len()))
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
    /// Monitor being dragged, and the group (or `Some(0)` = root drop zone) under the pointer.
    dragging: RwSignal<Option<i64>>,
    drag_over: RwSignal<Option<i64>>,
}

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum MoveCheck {
    Ok,
    /// Dropped on itself or on its current parent.
    Noop,
    /// A group dropped into itself or one of its descendants.
    Cycle,
}

/// Whether `dragged` may get `parent` (`None` = top level) as its group (upstream MonitorListItem.vue onDrop).
pub fn check_move(
    monitors: &BTreeMap<i64, Monitor>,
    dragged: i64,
    parent: Option<i64>,
) -> MoveCheck {
    let Some(m) = monitors.get(&dragged) else {
        return MoveCheck::Noop;
    };
    if parent == Some(dragged) || m.parent_id == parent {
        return MoveCheck::Noop;
    }
    let mut ancestor = parent;
    let mut hops = 0;
    while let Some(a) = ancestor {
        if a == dragged {
            return MoveCheck::Cycle;
        }
        hops += 1;
        ancestor = monitors
            .get(&a)
            .and_then(|m| m.parent_id)
            .filter(|_| hops <= monitors.len());
    }
    MoveCheck::Ok
}

/// Drag and drop: give `dragged` a new group. Loads the full monitor first, as upstream does.
fn move_monitor(dragged: i64, parent: Option<i64>) {
    let s = state::app();
    match s
        .monitors
        .with_untracked(|ms| check_move(ms, dragged, parent))
    {
        MoveCheck::Noop => return,
        MoveCheck::Cycle => return toast_error(t("Cannot move a group into its own subgroup")),
        MoveCheck::Ok => {}
    }
    leptos::task::spawn_local(async move {
        let path = format!("/api/monitors/{dragged}");
        let saved = match api::get::<Monitor>(&path).await {
            Ok(mut m) => {
                m.parent_id = parent;
                api::put::<_, Monitor>(&path, &m).await
            }
            Err(e) => Err(e),
        };
        match saved {
            Ok(m) => {
                s.monitors.update(|ms| {
                    ms.insert(m.id, m);
                });
                toast_success(t("Saved."));
            }
            Err(e) => toast_error(e),
        }
    });
}

/// Id written by `dragstart` (the data transfer is the source of truth; `ctx.dragging` only drives the styling).
fn dragged_id(ev: &leptos::ev::DragEvent) -> Option<i64> {
    ev.data_transfer()?
        .get_data("text/monitor-id")
        .ok()?
        .parse()
        .ok()
}

/// Ask before deleting `ids` (upstream Details.vue / MonitorList.vue): groups with children get the
/// "also delete the children" checkbox. `None` = declined, `Some(delete_children)` = go ahead.
pub async fn confirm_delete(ids: &[i64]) -> Option<bool> {
    let (groups, children) = state::app().monitors.with_untracked(|ms| {
        let is_group = |id: &i64| ms.get(id).is_some_and(|m| m.kind == "group");
        (
            ids.iter().filter(|id| is_group(id)).count(),
            ms.values()
                .filter(|m| {
                    m.parent_id
                        .is_some_and(|p| ids.contains(&p) && is_group(&p))
                })
                .count(),
        )
    });
    let message = match (ids.len(), groups) {
        (1, 1) => t("deleteGroupMsg"),
        (1, _) => t("deleteMonitorMsg"),
        _ => t("deleteMonitorsMsg"),
    };
    let checkbox = if children > 0 {
        tn("deleteChildrenMonitors", children as i64)
    } else {
        String::new()
    };
    confirm_checkbox(ConfirmOpts {
        message,
        danger: true,
        checkbox,
        ..Default::default()
    })
    .await
}

thread_local! {
    // Global so search, filters and selection survive route changes (the list remounts per route).
    static LIST: ListCtx = ListCtx {
        filter: RwSignal::new(Filter::default()),
        collapsed: RwSignal::new(load_collapsed()),
        select_mode: RwSignal::new(false),
        selected: RwSignal::new(HashSet::new()),
        show_filter: RwSignal::new(false),
        dragging: RwSignal::new(None),
        drag_over: RwSignal::new(None),
    };
}

/// Called from main() before mount so the list signals have no owner.
pub(crate) fn init() {
    LIST.with(|_| ());
}

fn item(r: Row, ctx: ListCtx, current: Memo<Option<i64>>, bar_theme: &str) -> AnyView {
    let s = state::app();
    let Row {
        m,
        depth,
        has_kids,
        height,
        ..
    } = r;
    let id = m.id;
    let is_group = m.kind == "group";
    // Memos so only the monitor whose data changed re-renders. Beats are only appended, so the cheap
    // `newest` key decides whether this row's list changed; only then is it copied.
    let newest = Memo::new(move |_| {
        s.heartbeats.with(|h| {
            h.get(&id)
                .and_then(|v| v.last().map(|b| (v.len(), b.id, b.time)))
        })
    });
    let beats = Memo::new(move |_| {
        newest.track();
        s.heartbeats
            .with_untracked(|h| h.get(&id).cloned().unwrap_or_default())
    });
    let last_status = Memo::new(move |_| beats.with(|b| b.last().map(|b| b.status)));
    let uptime = Memo::new(move |_| s.uptime.with(|u| u.get(&id).map(|u| u.uptime_24h)));
    let href = format!("/dashboard/{id}");
    let link_class = if bar_theme == "normal" {
        "monitor-link bar-normal"
    } else {
        "monitor-link"
    };
    let show_bar = bar_theme != "none";
    let aria = m.name.clone();
    view! {
        <div class="monitor-item-wrap" style=format!("height:{height}px")>
            <div class="monitor-item" class:active=move || current.get() == Some(id) class:disabled=!m.active
                class:drag-over=move || ctx.drag_over.get() == Some(id)
                style=format!("padding-left:{}px", 8 + depth * 20)
                draggable="true"
                on:dragstart=move |e| {
                    if let Some(dt) = e.data_transfer() {
                        let _ = dt.set_data("text/monitor-id", &id.to_string());
                        dt.set_effect_allowed("move");
                    }
                    ctx.dragging.set(Some(id));
                }
                on:dragend=move |_| { ctx.dragging.set(None); ctx.drag_over.set(None); }
                on:dragover=move |e| {
                    // Only groups take drops; anything else lets the event pass (no drop allowed there).
                    if is_group {
                        e.prevent_default();
                        ctx.drag_over.set(Some(id));
                    }
                }
                on:dragleave=move |_| if ctx.drag_over.get_untracked() == Some(id) { ctx.drag_over.set(None) }
                on:drop=move |e| {
                    if is_group {
                        e.prevent_default();
                        ctx.drag_over.set(None);
                        if let Some(dragged) = dragged_id(&e) {
                            move_monitor(dragged, Some(id));
                        }
                    }
                }>
                <Show when=move || ctx.select_mode.get()>
                    <input type="checkbox" class="form-check-input" aria-label=aria.clone()
                        prop:checked=move || ctx.selected.with(|s| s.contains(&id))
                        on:change=move |e| {
                            let on = event_target_checked(&e);
                            ctx.selected.update(|s| { if on { s.insert(id); } else { s.remove(&id); } });
                        }/>
                </Show>
                // As upstream (`hasChildren`): an empty group has no collapse toggle.
                {has_kids.then(|| view! {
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

async fn bulk(ids: Vec<i64>, action: &str, delete_children: bool) {
    let mut failed = 0;
    for id in &ids {
        let kind = state::app()
            .monitors
            .with_untracked(|m| m.get(id).map(|m| m.kind.clone()));
        // Already gone as a child of a group deleted earlier in this loop.
        let Some(kind) = kind else { continue };
        let r = if action == "delete" {
            state::delete_monitor(*id, delete_children && kind == "group").await
        } else {
            api::post::<_, ()>(&format!("/api/monitors/{id}/{action}"), &()).await
        };
        if let Err(e) = r {
            failed += 1;
            toast_error(e);
        } else if action != "delete" {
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

    // Heartbeats are only read (tracked) while a status filter is set.
    let shown = Memo::new(move |_| {
        let last = |id: i64| s.last_beat(id).map(|b| b.status);
        ctx.filter
            .with(|f| s.monitors.with(|ms| shown_ids(ms, &last, f)))
    });
    // Appearance setting (upstream heartbeatBarTheme): "normal" = bar beside the name, "bottom" = below, "none" = hidden.
    let bar_theme =
        StoredValue::new(state::local_get("heartbeatBarTheme").unwrap_or_else(|| "normal".into()));
    let scale = RwSignal::new(font_scale());
    let flat = Memo::new(move |_| {
        let kids = s.monitors.with(children_by_parent);
        let k = scale.get();
        let height = |m: &Monitor| bar_theme.with_value(|t| row_height(t, m, k));
        ctx.collapsed
            .with(|c| shown.with(|sh| flatten(&kids, c, sh.as_ref(), &height)))
    });
    // Only the rows in view (plus a margin) are in the DOM; thousands of monitors stay fast.
    let list_ref = NodeRef::<leptos::html::Div>::new();
    let scroll_top = RwSignal::new(0.0);
    let view_height = RwSignal::new(1200.0);
    // A queued frame can run after the list is gone: `try_` skips a disposed node ref.
    let measure = move || {
        if let Some(el) = list_ref.try_get_untracked().flatten() {
            scroll_top.set(f64::from(el.scroll_top()));
            view_height.set(f64::from(el.client_height()));
        }
    };
    Effect::new(move |_| {
        // Opening the filter or selection panel shrinks the list without a scroll or resize event.
        ctx.show_filter.track();
        ctx.select_mode.track();
        if list_ref.get().is_some() {
            request_animation_frame(measure);
        }
    });
    let resize = window_event_listener(leptos::ev::resize, move |_| {
        // Browser zoom and font changes also fire resize.
        let k = font_scale();
        if scale.get_untracked() != k {
            scale.set(k);
        }
        measure();
    });
    // A dragged row that scrolls out is unmounted and never gets its dragend; the mouse moving again
    // (no mouse events fire during a drag) or a drop anywhere ends the drag instead.
    let end_drag = move || {
        if ctx.dragging.get_untracked().is_some() {
            ctx.dragging.set(None);
            ctx.drag_over.set(None);
        }
    };
    let moved = window_event_listener(leptos::ev::mousemove, move |_| end_drag());
    let dropped = window_event_listener(leptos::ev::drop, move |_| end_drag());
    on_cleanup(move || {
        resize.remove();
        moved.remove();
        dropped.remove();
    });
    let span =
        Memo::new(move |_| flat.with(|rows| window(rows, scroll_top.get(), view_height.get(), 10)));
    let pad_top = move || {
        let (a, _) = span.get();
        flat.with(|r| r.get(a).map_or(0, |r| r.top))
    };
    let pad_bottom = move || {
        let (_, b) = span.get();
        flat.with(|r| {
            let total = r.last().map_or(0, |l| l.top + l.height);
            total - r.get(b).map_or(total, |r| r.top)
        })
    };
    let rows = move || {
        view! {
            <div style=move || format!("height:{}px", pad_top())></div>
            <For
                each=move || {
                    let (a, b) = span.get();
                    flat.with(|r| r[a..b].iter().map(|r| (r.clone(), fingerprint(&r.m))).collect::<Vec<_>>())
                }
                key=|(r, f)| (r.m.id, r.depth, r.has_kids, r.height, *f)
                children=move |(r, _)| bar_theme.with_value(|t| item(r, ctx, current, t))
            />
            <div style=move || format!("height:{}px", pad_bottom())></div>
        }
    };

    let run_bulk = move |action: &'static str| {
        let ids: Vec<i64> = ctx.selected.get_untracked().into_iter().collect();
        leptos::task::spawn_local(async move {
            let delete_children = match action {
                "pause" if !confirm(t("pauseMonitorMsg")).await => return,
                "delete" => match confirm_delete(&ids).await {
                    Some(c) => c,
                    None => return,
                },
                _ => false,
            };
            busy.set(true);
            bulk(ids, action, delete_children).await;
            busy.set(false);
            ctx.selected.set(HashSet::new());
            ctx.select_mode.set(false);
        });
    };

    // Bulk "add tag": the tag endpoint sets the full monitor list, so send its holders plus the selection.
    let bulk_tag = RwSignal::new(String::new());
    let add_tag = move |_| {
        let Ok(tag_id) = bulk_tag.get_untracked().parse::<i64>() else {
            return;
        };
        let ids: Vec<i64> = ctx.selected.get_untracked().into_iter().collect();
        // Additive on the server: a stale holder list here cannot untag anything.
        let body = serde_json::json!({ "monitor_ids": ids, "add": true });
        leptos::task::spawn_local(async move {
            busy.set(true);
            let res = api::put::<_, ()>(&format!("/api/tags/{tag_id}/monitors"), &body).await;
            busy.set(false);
            match res {
                Ok(()) => toast_success(t("Saved.")),
                Err(e) => toast_error(e),
            }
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
                                let (st, label) = (*st, *label);
                                view! {
                                    <label class="form-check">
                                        <input type="checkbox" class="form-check-input"
                                            prop:checked=move || ctx.filter.with(|f| f.status.contains(&st))
                                            on:change=move |_| ctx.filter.update(|f| toggle(&mut f.status, st))/>
                                        " "{move || t(label)}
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
                                {move || if ctx.collapsed.with(HashSet::is_empty) { t("Collapse All Groups") } else { t("Expand All Groups") }}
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
                        <Show when=move || s.tags.with(|t| !t.is_empty())>
                            <select class="form-select form-select-sm bulk-tag" aria-label=move || t("Add tag")
                                prop:value=move || bulk_tag.get() on:change=move |ev| bulk_tag.set(event_target_value(&ev))>
                                <option value="">{move || t("Add tag")}</option>
                                {move || s.tags.get().into_iter().map(|tag| view! {
                                    <option value=tag.id.to_string()>{tag.name.clone()}</option>
                                }).collect::<Vec<_>>()}
                            </select>
                            <button type="button" class="btn btn-sm btn-outline"
                                disabled=move || busy.get() || ctx.selected.with(HashSet::is_empty) || bulk_tag.with(String::is_empty)
                                on:click=add_tag>{move || t("Add")}</button>
                        </Show>
                        <span class="selected-count">{move || tn("selectedMonitorCountMsg", ctx.selected.with(|s| s.len()) as i64)}</span>
                    </div>
                </Show>
            </div>
            <div class="monitor-list" node_ref=list_ref on:scroll=move |_| measure()>
                // Shown while a grouped monitor is dragged: drop here to take it out of its group.
                <Show when=move || ctx.dragging.get().is_some_and(|d| s.monitors.with(|m| m.get(&d).is_some_and(|m| m.parent_id.is_some())))>
                    <div class="root-drop" class:drag-over=move || ctx.drag_over.get() == Some(0)
                        on:dragover=move |e| { e.prevent_default(); ctx.drag_over.set(Some(0)); }
                        on:dragleave=move |_| ctx.drag_over.set(None)
                        on:drop=move |e| {
                            e.prevent_default();
                            ctx.drag_over.set(None);
                            if let Some(dragged) = dragged_id(&e) {
                                move_monitor(dragged, None);
                            }
                        }>
                        {move || t("Remove from group")}
                    </div>
                </Show>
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
    fn flatten_and_window() {
        let ms: BTreeMap<i64, Monitor> = [
            mon(1, "g", None, "group", true),
            mon(2, "a", Some(1), "http", true),
            mon(3, "b", Some(1), "http", true),
            mon(4, "c", None, "http", true),
            mon(5, "empty", None, "group", true),
        ]
        .into_iter()
        .map(|m| (m.id, m))
        .collect();
        let kids = children_by_parent(&ms);
        let h = |_: &Monitor| 10;
        let ids = |r: &[Row]| {
            r.iter()
                .map(|r| (r.m.id, r.depth, r.top))
                .collect::<Vec<_>>()
        };
        let all = flatten(&kids, &HashSet::new(), None, &h);
        assert_eq!(
            ids(&all),
            [(4, 0, 0), (5, 0, 10), (1, 0, 20), (2, 1, 30), (3, 1, 40)]
        );
        assert!(
            all[2].has_kids && !all[1].has_kids,
            "an empty group has no toggle"
        );
        let folded = flatten(&kids, &HashSet::from([1]), None, &h);
        assert_eq!(ids(&folded), [(4, 0, 0), (5, 0, 10), (1, 0, 20)]);
        let only = flatten(&kids, &HashSet::new(), Some(&HashSet::from([1, 3])), &h);
        assert_eq!(ids(&only), [(1, 0, 0), (3, 1, 10)]);
        // Viewport 15..35 touches rows 1..=3; overscan widens and clamps.
        assert_eq!(window(&all, 15.0, 20.0, 0), (1, 4));
        assert_eq!(window(&all, 15.0, 20.0, 2), (0, 5));
        assert_eq!(window(&all, 500.0, 20.0, 1), (4, 5));
        assert_eq!(window(&[], 0.0, 20.0, 3), (0, 0));
    }

    #[test]
    fn drag_and_drop_rules() {
        let ms: BTreeMap<i64, Monitor> = [
            mon(1, "g", None, "group", true),
            mon(2, "sub", Some(1), "group", true),
            mon(3, "m", Some(2), "http", true),
            mon(4, "free", None, "http", true),
        ]
        .into_iter()
        .map(|m| (m.id, m))
        .collect();
        assert_eq!(check_move(&ms, 4, Some(2)), MoveCheck::Ok);
        assert_eq!(check_move(&ms, 3, None), MoveCheck::Ok);
        assert_eq!(check_move(&ms, 3, Some(2)), MoveCheck::Noop);
        assert_eq!(check_move(&ms, 4, None), MoveCheck::Noop);
        assert_eq!(check_move(&ms, 1, Some(1)), MoveCheck::Noop);
        assert_eq!(check_move(&ms, 1, Some(2)), MoveCheck::Cycle);
        assert_eq!(check_move(&ms, 9, Some(1)), MoveCheck::Noop);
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
        let ids = |f: Filter| {
            let mut v: Vec<i64> = shown_ids(&ms, &last, &f)
                .expect("filtered")
                .into_iter()
                .collect();
            v.sort_unstable();
            v
        };
        assert!(shown_ids(&ms, &last, &Filter::default()).is_none());
        let search = |q: &str| Filter {
            search: q.into(),
            ..Default::default()
        };
        assert_eq!(ids(search("prod")), [1, 2]); // the group above a match is shown
        assert_eq!(ids(search("group")), [1]);
        let f = Filter {
            status: vec![Status::Down],
            ..Default::default()
        };
        assert_eq!(ids(f), [1, 2]);
        let f = Filter {
            active: vec![false],
            ..Default::default()
        };
        assert_eq!(ids(f), [3]); // orphan: its missing parent is skipped
        let f = Filter {
            tags: vec![8],
            ..Default::default()
        };
        assert!(ids(f).is_empty());
        // A parent cycle cannot loop forever.
        let mut cyc = ms.clone();
        cyc.get_mut(&1).expect("group").parent_id = Some(2);
        let f = search("api");
        assert_eq!(shown_ids(&cyc, &last, &f).map(|s| s.len()), Some(2));
    }
}
