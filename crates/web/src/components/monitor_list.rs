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
use super::status_badge::status_text;
use super::tags::TagBadge;
use super::toast::{toast_error, toast_success};
use super::uptime::format_uptime;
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

/// One condition of the search box: `status:down tag:prod type:http latency>800 uptime<99`; other
/// words match names, URLs and tags. All conditions must hold.
#[derive(Clone, Debug, PartialEq)]
pub enum Term {
    Word(String),
    /// `None` = paused.
    Status(Option<Status>),
    Tag(String),
    Type(String),
    /// Last response time in ms.
    Latency(Ordering, f64),
    /// Uptime in percent over the list's period.
    Uptime(Ordering, f64),
}

const QUERY_KEYS: [&str; 5] = ["status:", "tag:", "type:", "latency>", "uptime<"];
const STATUS_WORDS: [&str; 5] = ["up", "down", "pending", "maintenance", "paused"];

fn status_word(v: &str) -> Option<Option<Status>> {
    Some(match v {
        "up" => Some(Status::Up),
        "down" => Some(Status::Down),
        "pending" => Some(Status::Pending),
        "maintenance" => Some(Status::Maintenance),
        "paused" => None,
        _ => return None,
    })
}

pub fn parse_query(q: &str) -> Vec<Term> {
    q.split_whitespace()
        .filter_map(|tok| {
            let lower = tok.to_lowercase();
            // A picked key suggestion without its value yet filters nothing (instead of everything).
            if matches!(
                lower.as_str(),
                "status:"
                    | "is:"
                    | "tag:"
                    | "type:"
                    | "latency>"
                    | "latency<"
                    | "uptime>"
                    | "uptime<"
            ) {
                return None;
            }
            if let Some((k, v)) = lower.split_once(':') {
                match k {
                    "status" | "is" => {
                        if let Some(st) = status_word(v) {
                            return Some(Term::Status(st));
                        }
                    }
                    "tag" if !v.is_empty() => return Some(Term::Tag(v.into())),
                    "type" if !v.is_empty() => return Some(Term::Type(v.into())),
                    _ => {}
                }
            }
            for key in ["latency", "uptime"] {
                let Some(rest) = lower.strip_prefix(key) else {
                    continue;
                };
                let op = match rest.chars().next() {
                    Some('>') => Ordering::Greater,
                    Some('<') => Ordering::Less,
                    _ => continue,
                };
                if let Ok(n) = rest[1..].trim_end_matches(['%', 'm', 's']).parse::<f64>() {
                    return Some(if key == "latency" {
                        Term::Latency(op, n)
                    } else {
                        Term::Uptime(op, n)
                    });
                }
            }
            Some(Term::Word(lower))
        })
        .collect()
}

/// Completions for the last word of the search box: query keys, then their values.
pub fn suggestions(q: &str, types: &[String], tags: &[String]) -> Vec<String> {
    if q.is_empty() || q.ends_with(char::is_whitespace) {
        return Vec::new();
    }
    let last = q
        .rsplit(char::is_whitespace)
        .next()
        .unwrap_or_default()
        .to_lowercase();
    let out: Vec<String> = match last.split_once(':') {
        Some((k, v)) => {
            let values: Vec<String> = match k {
                "status" => STATUS_WORDS.iter().map(|s| s.to_string()).collect(),
                "type" => types.to_vec(),
                "tag" => tags.iter().map(|t| t.to_lowercase()).collect(),
                _ => Vec::new(),
            };
            values
                .into_iter()
                .filter(|x| x.starts_with(v) && x != v)
                .map(|x| format!("{k}:{x}"))
                .collect()
        }
        None => QUERY_KEYS
            .iter()
            .filter(|k| k.starts_with(&last) && **k != last)
            .map(|k| k.to_string())
            .collect(),
    };
    out.into_iter().take(8).collect()
}

/// The search box with its last word replaced by a completion.
pub fn apply_suggestion(q: &str, s: &str) -> String {
    let head = q.trim_end_matches(|c: char| !c.is_whitespace());
    let tail = if s.ends_with([':', '>', '<']) {
        ""
    } else {
        " "
    };
    format!("{head}{s}{tail}")
}

/// Live values the filter may look at; each is only called when a filter or term needs it.
pub struct Facts<'a> {
    pub last: &'a dyn Fn(i64) -> Option<Status>,
    pub ping: &'a dyn Fn(i64) -> Option<f64>,
    /// 0..=1 over the list's uptime period.
    pub uptime: &'a dyn Fn(i64) -> Option<f64>,
}

/// Uptime of a summary for the list period (0 = 24 h, 1 = 30 days, 2 = 1 year).
pub fn period_uptime(u: &ruptime_core::UptimeSummary, period: u8) -> f64 {
    match period {
        1 => u.uptime_30d,
        2 => u.uptime_1y,
        _ => u.uptime_24h,
    }
}

/// Upstream sortFunc: active first, then weight descending, then name.
pub fn sort_cmp(a: &Monitor, b: &Monitor) -> Ordering {
    b.active
        .cmp(&a.active)
        .then(b.weight.cmp(&a.weight))
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
}

/// Upstream filterFunc for one monitor (group pass-through is handled by `shown_ids`); `terms` is
/// the parsed search box.
pub fn matches(m: &Monitor, terms: &[Term], x: &Facts, f: &Filter) -> bool {
    let tag_has = |w: &str| {
        m.tags
            .iter()
            .any(|t| t.name.to_lowercase().contains(w) || t.value.to_lowercase().contains(w))
    };
    let cmp =
        |v: Option<f64>, op: Ordering, n: f64| v.is_some_and(|v| v.partial_cmp(&n) == Some(op));
    let search = terms.iter().all(|t| match t {
        Term::Word(w) => {
            m.name.to_lowercase().contains(w.as_str())
                || m.url
                    .as_deref()
                    .is_some_and(|u| u.to_lowercase().contains(w.as_str()))
                || tag_has(w)
        }
        Term::Status(None) => !m.active,
        Term::Status(Some(s)) => m.active && (x.last)(m.id) == Some(*s),
        Term::Tag(v) => tag_has(v),
        Term::Type(v) => m.kind.to_lowercase().contains(v.as_str()),
        Term::Latency(op, n) => cmp((x.ping)(m.id), *op, *n),
        Term::Uptime(op, n) => cmp((x.uptime)(m.id).map(|u| u * 100.0), *op, *n),
    });
    let status =
        f.status.is_empty() || (m.active && (x.last)(m.id).is_some_and(|s| f.status.contains(&s)));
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
pub fn shown_ids(monitors: &BTreeMap<i64, Monitor>, x: &Facts, f: &Filter) -> Option<HashSet<i64>> {
    if f.search.trim().is_empty() && f.is_empty() {
        return None;
    }
    let terms = parse_query(&f.search);
    let mut shown = HashSet::new();
    for m in monitors.values().filter(|m| matches(m, &terms, x, f)) {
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

/// Ids of the monitors the search and filters match (without the groups above them).
pub fn matching_ids(monitors: &BTreeMap<i64, Monitor>, x: &Facts, f: &Filter) -> HashSet<i64> {
    let terms = parse_query(&f.search);
    monitors
        .values()
        .filter(|m| matches(m, &terms, x, f))
        .map(|m| m.id)
        .collect()
}

/// How many monitors each filter option would match: [up, down, pending, maintenance], [paused,
/// running], per tag.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Counts {
    pub status: [usize; 4],
    pub active: [usize; 2],
    pub tags: HashMap<i64, usize>,
}

fn status_index(s: Status) -> usize {
    match s {
        Status::Up => 0,
        Status::Down => 1,
        Status::Pending => 2,
        Status::Maintenance => 3,
    }
}

pub fn count_facets(
    monitors: &BTreeMap<i64, Monitor>,
    last: &dyn Fn(i64) -> Option<Status>,
) -> Counts {
    let mut c = Counts::default();
    for m in monitors.values() {
        c.active[usize::from(m.active)] += 1;
        if m.active
            && let Some(s) = last(m.id)
        {
            c.status[status_index(s)] += 1;
        }
        for t in &m.tags {
            *c.tags.entry(t.tag_id).or_default() += 1;
        }
    }
    c
}

/// One rendered row of the list: the group tree flattened in display order.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub m: Monitor,
    pub depth: usize,
    pub has_kids: bool,
    /// A copy in the pinned section at the top.
    pub pinned: bool,
    /// Offset from the top of the list and height, in px.
    pub top: u32,
    pub height: u32,
}

/// Row height in px for the heartbeat bar theme ("normal", "bottom", "none"), matching style.css:
/// the fixed-height item (38 px, 62 with the bar below; tags share the name's line) plus 1 px above and below.
/// `scale`: the root font size / 16, so a larger browser font gets taller rows.
pub fn row_height(theme: &str, scale: f64) -> u32 {
    let px = if theme == "bottom" { 62 } else { 38 } + 2;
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

/// Rows to show: the `pinned` monitors first, then depth-first from the roots, skipping collapsed
/// groups' children and, with a filter, everything not in `shown` (a hidden group has no shown
/// children, see `shown_ids`).
pub fn flatten(
    kids: &Children,
    collapsed: &HashSet<i64>,
    shown: Option<&HashSet<i64>>,
    pinned: &[Monitor],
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
                pinned: false,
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
    let mut top = 0;
    for m in pinned
        .iter()
        .filter(|m| shown.is_none_or(|s| s.contains(&m.id)))
    {
        let h = height(m);
        out.push(Row {
            m: m.clone(),
            depth: 0,
            has_kids: false,
            pinned: true,
            top,
            height: h,
        });
        top += h;
    }
    walk(
        None,
        0,
        (kids, collapsed, shown, height),
        &mut out,
        &mut top,
    );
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
    /// Monitors pinned to the top of the list (localStorage "pinnedMonitors").
    pinned: RwSignal<HashSet<i64>>,
    /// Uptime period of the list badges: 0 = 24 h, 1 = 30 days, 2 = 1 year (localStorage "listUptimePeriod").
    period: RwSignal<u8>,
    /// Scroll position of the list, restored when it remounts (after a delete or an edit navigates).
    scroll: RwSignal<f64>,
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
        pinned: RwSignal::new(
            state::local_get("pinnedMonitors")
                .and_then(|s| serde_json::from_str(&s).ok())
                .unwrap_or_default(),
        ),
        period: RwSignal::new(
            state::local_get("listUptimePeriod")
                .and_then(|v| v.parse().ok())
                .unwrap_or(0),
        ),
        scroll: RwSignal::new(0.0),
    };
}

fn toggle_pin(ctx: ListCtx, id: i64) {
    ctx.pinned.update(|p| {
        if !p.remove(&id) {
            p.insert(id);
        }
        state::local_set(
            "pinnedMonitors",
            &serde_json::to_string(p).unwrap_or_default(),
        );
    });
}

fn uptime_title(period: u8) -> String {
    match period {
        1 => tn("days", 30),
        2 => tn("days", 365),
        _ => tn("hours", 24),
    }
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
        pinned,
        ..
    } = r;
    let id = m.id;
    let is_group = m.kind == "group";
    // Dropping on a group moves into it; on any other row, next to that row (out of a group, too).
    let drop_parent = if is_group { Some(m.id) } else { m.parent_id };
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
    let uptime = Memo::new(move |_| {
        let p = ctx.period.get();
        s.uptime.with(|u| u.get(&id).map(|u| period_uptime(u, p)))
    });
    let active = m.active;
    let toggle_active = move |_| {
        leptos::task::spawn_local(async move {
            if active && !confirm(t("pauseMonitorMsg")).await {
                return;
            }
            bulk(vec![id], if active { "pause" } else { "resume" }, false).await;
        });
    };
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
            <div class="monitor-item" class:bar-bottom=bar_theme == "bottom" class:active=move || current.get() == Some(id) class:disabled=!m.active
                class:pinned=pinned
                class:row-down=move || active && last_status.get() == Some(Status::Down)
                class:row-pending=move || active && last_status.get() == Some(Status::Pending)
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
                    e.prevent_default();
                    e.stop_propagation();
                    if is_group { ctx.drag_over.set(Some(id)); }
                }
                on:dragleave=move |_| if ctx.drag_over.get_untracked() == Some(id) { ctx.drag_over.set(None) }
                on:drop=move |e| {
                    e.prevent_default();
                    e.stop_propagation();
                    ctx.drag_over.set(None);
                    if let Some(dragged) = dragged_id(&e).filter(|d| *d != id) {
                        move_monitor(dragged, drop_parent);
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
                        <StatusPill value=uptime status=last_status paused=!active title=Signal::derive(move || uptime_title(ctx.period.get()))/>
                        {pinned.then(|| view! { <span class="pin-mark" aria-hidden="true"><Icon name="star"/></span> })}
                        <span class="monitor-name">{m.name.clone()}</span>
                        {(!m.tags.is_empty()).then(|| view! {
                            <div class="tags">
                                {m.tags.iter().map(|tg| view! { <TagBadge name=tg.name.clone() color=tg.color.clone() value=tg.value.clone()/> }).collect::<Vec<_>>()}
                            </div>
                        })}
                    </div>
                    {show_bar.then(|| view! { <HeartbeatBar small=true beats=beats/> })}
                </A>
                <div class="row-actions">
                    <button type="button" class="btn-icon" class:on=move || ctx.pinned.with(|p| p.contains(&id))
                        title=move || if ctx.pinned.with(|p| p.contains(&id)) { t("Unpin") } else { t("Pin") }
                        on:click=move |_| toggle_pin(ctx, id)><Icon name="star"/></button>
                    <button type="button" class="btn-icon" title=move || if active { t("Pause") } else { t("Resume") }
                        on:click=toggle_active><Icon name=if active { "pause" } else { "play" }/></button>
                    <A href=format!("/edit/{id}") attr:class="btn-icon" attr:title=move || t("Edit")><Icon name="edit"/></A>
                    <A href=format!("/clone/{id}") attr:class="btn-icon" attr:title=move || t("Clone")><Icon name="clone"/></A>
                    <a class="btn-icon" href=format!("/dashboard/{id}") target="_blank" rel="noopener" title=move || t("Open in new tab")>
                        <Icon name="external"/>
                    </a>
                </div>
            </div>
        </div>
    }
    .into_any()
}

/// Uptime pill of a list row: a status icon (up, down, pending, maintenance, paused, no data) and the uptime.
#[component]
fn StatusPill(
    #[prop(into)] value: Signal<Option<f64>>,
    #[prop(into)] status: Signal<Option<Status>>,
    paused: bool,
    #[prop(into)] title: Signal<String>,
) -> impl IntoView {
    let kind = move || match (paused, status.get()) {
        (true, _) => ("paused", "pause"),
        (_, Some(Status::Up)) => ("up", "check"),
        (_, Some(Status::Down)) => ("down", "x"),
        (_, Some(Status::Pending)) => ("pending", "clock"),
        (_, Some(Status::Maintenance)) => ("maintenance", "wrench"),
        (_, None) => ("unknown", "help"),
    };
    view! {
        <span class=move || format!("status-pill st-{}", kind().0) title=move || title.get()>
            {move || view! { <Icon name=kind().1 size=14/> }}
            <span class="visually-hidden">{move || if paused { t("filterActivePaused") } else { status_text(status.get()) }}" "</span>
            {move || format_uptime(value.get())}
        </span>
    }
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

    // Live values are read untracked; the memo only re-runs on what the filter looks at (statuses
    // change rarely, response times on every beat).
    let last = move |id: i64| {
        s.heartbeats
            .with_untracked(|h| h.get(&id).and_then(|v| v.last()).map(|b| b.status))
    };
    let ping = move |id: i64| {
        s.heartbeats
            .with_untracked(|h| h.get(&id).and_then(|v| v.last()).and_then(|b| b.ping))
    };
    let uptime = move |id: i64| {
        let p = ctx.period.get_untracked();
        s.uptime
            .with_untracked(|u| u.get(&id).map(|u| period_uptime(u, p)))
    };
    let shown = Memo::new(move |_| {
        ctx.filter.with(|f| {
            let terms = parse_query(&f.search);
            if !f.status.is_empty() || terms.iter().any(|t| matches!(t, Term::Status(Some(_)))) {
                s.status_rev.track();
            }
            if terms.iter().any(|t| matches!(t, Term::Latency(..))) {
                s.heartbeats.track();
            }
            if terms.iter().any(|t| matches!(t, Term::Uptime(..))) {
                s.uptime.track();
                ctx.period.track();
            }
            let x = Facts {
                last: &last,
                ping: &ping,
                uptime: &uptime,
            };
            s.monitors.with(|ms| shown_ids(ms, &x, f))
        })
    });
    let counts = Memo::new(move |_| {
        if !ctx.show_filter.get() {
            return Counts::default();
        }
        s.status_rev.track();
        s.monitors.with(|ms| count_facets(ms, &last))
    });
    let suggest = Memo::new(move |_| {
        let types: Vec<String> = s
            .monitor_types
            .with(|t| t.iter().map(|t| t.id.clone()).collect());
        let tags: Vec<String> = s.tags.with(|t| t.iter().map(|t| t.name.clone()).collect());
        ctx.filter.with(|f| suggestions(&f.search, &types, &tags))
    });
    let select_all = move || {
        let f = ctx.filter.get_untracked();
        let x = Facts {
            last: &last,
            ping: &ping,
            uptime: &uptime,
        };
        ctx.selected
            .set(s.monitors.with_untracked(|ms| matching_ids(ms, &x, &f)));
    };
    // Appearance setting (upstream heartbeatBarTheme): "normal" = bar beside the name, "bottom" = below, "none" = hidden.
    let bar_theme =
        StoredValue::new(state::local_get("heartbeatBarTheme").unwrap_or_else(|| "normal".into()));
    let scale = RwSignal::new(font_scale());
    let flat = Memo::new(move |_| {
        let kids = s.monitors.with(children_by_parent);
        let mut pins: Vec<Monitor> = ctx.pinned.with(|p| {
            s.monitors
                .with(|ms| p.iter().filter_map(|id| ms.get(id).cloned()).collect())
        });
        pins.sort_by(sort_cmp);
        let k = scale.get();
        let height = |_: &Monitor| bar_theme.with_value(|t| row_height(t, k));
        ctx.collapsed
            .with(|c| shown.with(|sh| flatten(&kids, c, sh.as_ref(), &pins, &height)))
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
    // Back to where the list was before it remounted, once its rows exist (until then it cannot scroll).
    let restored = StoredValue::new(false);
    Effect::new(move |_| {
        if restored.get_value() || !s.loaded.get() || flat.with(Vec::is_empty) {
            return;
        }
        if list_ref.get().is_some() {
            restored.set_value(true);
            request_animation_frame(move || {
                if let Some(el) = list_ref.try_get_untracked().flatten() {
                    el.set_scroll_top(ctx.scroll.get_untracked() as i32);
                    measure();
                    // the browser may clamp it (shorter list): keep what really applied
                    ctx.scroll.set(scroll_top.get_untracked());
                }
            });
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
                key=|(r, f)| (r.m.id, r.depth, r.has_kids, r.pinned, r.height, *f)
                children=move |(r, _)| bar_theme.with_value(|t| item(r, ctx, current, t))
            />
            <div style=move || format!("height:{}px", pad_bottom())></div>
            <Show when=move || flat.with(Vec::is_empty)>
                <EmptyFilter/>
            </Show>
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
                            aria-label=move || t("Search monitored sites") title=move || t("searchSyntaxHelp")
                            prop:value=move || ctx.filter.with(|f| f.search.clone())
                            on:input=move |e| ctx.filter.update(|f| f.search = event_target_value(&e))/>
                        <Show when=move || ctx.filter.with(|f| !f.search.is_empty())>
                            <button type="button" class="btn-icon search-clear" title=move || t("Clear")
                                on:click=move |_| ctx.filter.update(|f| f.search.clear())><Icon name="x"/></button>
                        </Show>
                        <Show when=move || suggest.with(|v| !v.is_empty())>
                            <div class="search-suggest">
                                {move || suggest.get().into_iter().map(|sg| {
                                    let label = sg.clone();
                                    view! {
                                        <button type="button" class="chip"
                                            on:click=move |_| ctx.filter.update(|f| f.search = apply_suggestion(&f.search, &sg))>
                                            {label}
                                        </button>
                                    }
                                }).collect::<Vec<_>>()}
                            </div>
                        </Show>
                    </div>
                    <button type="button" class="btn-icon" class:filter-active=move || ctx.select_mode.get()
                        title=move || t("Select") aria-label=move || t("Select")
                        aria-pressed=move || ctx.select_mode.get().to_string()
                        on:click=move |_| {
                            let on = !ctx.select_mode.get_untracked();
                            ctx.select_mode.set(on);
                            if !on { ctx.selected.set(HashSet::new()); }
                        }>
                        <Icon name="check"/>
                    </button>
                    <input type="checkbox" class="form-check-input"
                        title=move || t("selectAllMonitorsAria") aria-label=move || t("selectAllMonitorsAria")
                        prop:checked=move || ctx.select_mode.get() && !ctx.selected.with(HashSet::is_empty)
                        on:change=move |e| {
                            if event_target_checked(&e) {
                                ctx.select_mode.set(true);
                                select_all();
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
                        <div class="filter-tokens">
                            {["status:", "tag:", "type:", "latency>", "uptime<"].into_iter().map(|tok| view! {
                                <button type="button" class="token" title=move || t("searchSyntaxHelp")
                                    on:click=move |_| ctx.filter.update(|f| {
                                        if !f.search.is_empty() && !f.search.ends_with(' ') { f.search.push(' '); }
                                        f.search.push_str(tok);
                                    })>{tok}</button>
                            }).collect::<Vec<_>>()}
                        </div>
                        <div class="filter-group">
                            <strong>{move || t("Status")}</strong>
                            {status_opts.iter().map(|(st, label)| {
                                let (st, label) = (*st, *label);
                                let cls = match st {
                                    Status::Up => "facet st-up",
                                    Status::Down => "facet st-down",
                                    Status::Pending => "facet st-pending",
                                    Status::Maintenance => "facet st-maintenance",
                                };
                                view! {
                                    <button type="button" class=cls
                                        aria-pressed=move || ctx.filter.with(|f| f.status.contains(&st)).to_string()
                                        on:click=move |_| ctx.filter.update(|f| toggle(&mut f.status, st))>
                                        {move || t(label)}
                                        <span class="facet-count">{move || counts.with(|c| c.status[status_index(st)])}</span>
                                    </button>
                                }
                            }).collect::<Vec<_>>()}
                        </div>
                        <div class="filter-group">
                            <strong>{move || t("Active")}</strong>
                            {[(true, "Running"), (false, "filterActivePaused")].into_iter().map(|(a, label)| view! {
                                <button type="button" class="facet"
                                    aria-pressed=move || ctx.filter.with(|f| f.active.contains(&a)).to_string()
                                    on:click=move |_| ctx.filter.update(|f| toggle(&mut f.active, a))>
                                    {t(label)}
                                    <span class="facet-count">{move || counts.with(|c| c.active[usize::from(a)])}</span>
                                </button>
                            }).collect::<Vec<_>>()}
                        </div>
                        <div class="filter-group">
                            <strong>{move || t("Tags")}</strong>
                            {move || s.tags.get().into_iter().map(|tag| {
                                let id = tag.id;
                                view! {
                                    <button type="button" class="facet"
                                        aria-pressed=move || ctx.filter.with(|f| f.tags.contains(&id)).to_string()
                                        on:click=move |_| ctx.filter.update(|f| toggle(&mut f.tags, id))>
                                        {tag.name.clone()}
                                        <span class="facet-count">{move || counts.with(|c| c.tags.get(&id).copied().unwrap_or(0))}</span>
                                    </button>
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
                <div class="list-meta">
                    <span class="text-muted">{move || {
                        let total = s.monitors.with(BTreeMap::len);
                        match shown.with(|v| v.as_ref().map(HashSet::len)) {
                            Some(n) => format!("{n} / {total}"),
                            None => tn("monitorCount", total as i64),
                        }
                    }}</span>
                    <div class="btn-group" role="group" aria-label=move || t("Uptime")>
                        {[(0u8, "24h"), (1, "30d"), (2, "1y")].into_iter().map(|(p, label)| view! {
                            <button type="button" class="btn btn-sm" class:btn-primary=move || ctx.period.get() == p
                                class:btn-outline=move || ctx.period.get() != p
                                on:click=move |_| { ctx.period.set(p); state::local_set("listUptimePeriod", &p.to_string()); }>
                                {label}
                            </button>
                        }).collect::<Vec<_>>()}
                    </div>
                </div>
            </div>
            // Dropped on the list outside any row: out of its group, to the top level.
            <div class="monitor-list" node_ref=list_ref on:scroll=move |_| {
                    measure();
                    // only real scrolling is saved, not the 0 of a freshly mounted list
                    if restored.get_value() { ctx.scroll.set(scroll_top.get_untracked()); }
                }
                on:dragover=move |e| e.prevent_default()
                on:drop=move |e| {
                    e.prevent_default();
                    if let Some(dragged) = dragged_id(&e) { move_monitor(dragged, None); }
                }>
                <Show when=move || s.loaded.get() fallback=|| view! { <div class="list-loading">"…"</div> }>
                    <Show when=move || !s.monitors.with(BTreeMap::is_empty)
                        fallback=|| view! { <div class="text-center mt-3">{t("No Monitors, please")}" "<A href="/add">{t("add one")}</A></div> }>
                        {rows}
                    </Show>
                </Show>
            </div>
                <Show when=move || ctx.select_mode.get()>
                    <div class="selection-row selection-bar">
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
    }
}

/// Shown when the filters match nothing: each active filter as a chip that removes it.
#[component]
fn EmptyFilter() -> impl IntoView {
    let s = state::app();
    let ctx = LIST.with(|l| *l);
    let chip = move |label: String, remove: Box<dyn Fn(&mut Filter) + Send + Sync>| {
        view! {
            <button type="button" class="chip" on:click=move |_| ctx.filter.update(|f| remove(f))>
                {label}" ×"
            </button>
        }
    };
    let chips = move || {
        let f = ctx.filter.get();
        let mut v = Vec::new();
        if !f.search.trim().is_empty() {
            v.push(chip(
                format!("\u{201c}{}\u{201d}", f.search.trim()),
                Box::new(|f| f.search.clear()),
            ));
        }
        for st in f.status.clone() {
            let label = match st {
                Status::Up => t("Up"),
                Status::Down => t("Down"),
                Status::Pending => t("Pending"),
                Status::Maintenance => t("statusMaintenance"),
            };
            v.push(chip(
                label,
                Box::new(move |f| f.status.retain(|x| *x != st)),
            ));
        }
        for a in f.active.clone() {
            let label = if a {
                t("Running")
            } else {
                t("filterActivePaused")
            };
            v.push(chip(label, Box::new(move |f| f.active.retain(|x| *x != a))));
        }
        for id in f.tags.clone() {
            let name = s
                .tags
                .with(|ts| ts.iter().find(|t| t.id == id).map(|t| t.name.clone()));
            v.push(chip(
                name.unwrap_or_default(),
                Box::new(move |f| f.tags.retain(|x| *x != id)),
            ));
        }
        v
    };
    view! {
        <div class="empty-filter">
            <p>{move || t("noMonitorsMatch")}</p>
            <div class="chips">{chips}</div>
            <button type="button" class="btn btn-sm btn-outline" on:click=move |_| ctx.filter.set(Filter::default())>
                {move || t("Clear all")}
            </button>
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
        let all = flatten(&kids, &HashSet::new(), None, &[], &h);
        assert_eq!(
            ids(&all),
            [(4, 0, 0), (5, 0, 10), (1, 0, 20), (2, 1, 30), (3, 1, 40)]
        );
        assert!(
            all[2].has_kids && !all[1].has_kids,
            "an empty group has no toggle"
        );
        let folded = flatten(&kids, &HashSet::from([1]), None, &[], &h);
        assert_eq!(ids(&folded), [(4, 0, 0), (5, 0, 10), (1, 0, 20)]);
        let only = flatten(
            &kids,
            &HashSet::new(),
            Some(&HashSet::from([1, 3])),
            &[],
            &h,
        );
        assert_eq!(ids(&only), [(1, 0, 0), (3, 1, 10)]);
        // Viewport 15..35 touches rows 1..=3; overscan widens and clamps.
        assert_eq!(window(&all, 15.0, 20.0, 0), (1, 4));
        assert_eq!(window(&all, 15.0, 20.0, 2), (0, 5));
        assert_eq!(window(&all, 500.0, 20.0, 1), (4, 5));
        assert_eq!(window(&[], 0.0, 20.0, 3), (0, 0));
        // Pinned monitors come first (and still in their place), unless the filter hides them.
        let pins = [ms[&3].clone()];
        let pinned = flatten(&kids, &HashSet::new(), None, &pins, &h);
        assert_eq!(
            (pinned[0].m.id, pinned[0].pinned, pinned.len()),
            (3, true, 6)
        );
        assert_eq!(pinned[1].top, 10);
        let hidden = flatten(&kids, &HashSet::new(), Some(&HashSet::from([1])), &pins, &h);
        assert!(hidden.iter().all(|r| !r.pinned));
    }

    #[test]
    fn query_parsing_and_suggestions() {
        assert_eq!(
            parse_query("API status:Down tag:prod latency>800ms uptime<99.5% type:http x:y"),
            [
                Term::Word("api".into()),
                Term::Status(Some(Status::Down)),
                Term::Tag("prod".into()),
                Term::Latency(Ordering::Greater, 800.0),
                Term::Uptime(Ordering::Less, 99.5),
                Term::Type("http".into()),
                Term::Word("x:y".into()),
            ]
        );
        assert_eq!(
            parse_query("status:nope"),
            [Term::Word("status:nope".into())]
        );
        assert_eq!(
            parse_query("api status: latency>"),
            [Term::Word("api".into())]
        );
        let types = ["http".to_string(), "dns".to_string()];
        let tags = ["Prod".to_string()];
        assert_eq!(suggestions("st", &types, &tags), ["status:"]);
        assert_eq!(suggestions("api status:d", &types, &tags), ["status:down"]);
        assert_eq!(
            suggestions("type:", &types, &tags),
            ["type:http", "type:dns"]
        );
        assert_eq!(suggestions("tag:p", &types, &tags), ["tag:prod"]);
        assert!(suggestions("status:down ", &types, &tags).is_empty());
        assert!(suggestions("status:down", &types, &tags).is_empty());
        assert_eq!(apply_suggestion("api st", "status:"), "api status:");
        assert_eq!(
            apply_suggestion("api status:d", "status:down"),
            "api status:down "
        );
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
        let ping = |id: i64| if id == 2 { Some(950.0) } else { None };
        let uptime = |id: i64| if id == 2 { Some(0.97) } else { Some(1.0) };
        let x = Facts {
            last: &last,
            ping: &ping,
            uptime: &uptime,
        };
        let ids = |f: Filter| {
            let mut v: Vec<i64> = shown_ids(&ms, &x, &f)
                .expect("filtered")
                .into_iter()
                .collect();
            v.sort_unstable();
            v
        };
        assert!(shown_ids(&ms, &x, &Filter::default()).is_none());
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
        assert_eq!(shown_ids(&cyc, &x, &f).map(|s| s.len()), Some(2));
        // Query terms.
        assert_eq!(ids(search("status:down")), [1, 2]);
        assert_eq!(ids(search("status:paused")), [3]);
        assert_eq!(ids(search("tag:prod type:http")), [1, 2]);
        assert_eq!(ids(search("latency>800")), [1, 2]);
        assert!(ids(search("latency<800")).is_empty());
        assert_eq!(ids(search("uptime<99")), [1, 2]);
        assert_eq!(ids(search("api status:up")), Vec::<i64>::new());
        // Select all takes the matches, not the groups above them.
        let mut m: Vec<i64> = matching_ids(&ms, &x, &search("prod")).into_iter().collect();
        m.sort_unstable();
        assert_eq!(m, [2]);
        let c = count_facets(&ms, &last);
        assert_eq!(
            (c.status, c.active, c.tags.get(&7)),
            ([0, 1, 0, 0], [1, 2], Some(&1))
        );
    }
}
