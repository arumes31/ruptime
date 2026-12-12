//! Status page editor /status/:slug/edit (upstream pages/StatusPage.vue edit mode + IncidentEditForm).
//! OWNER: web-admin agent.
use crate::api;
use crate::components::admin::common::{
    PlainText, event_file, js_call, options, read_file_data_url,
};
use crate::components::confirm::confirm;
use crate::components::format::fmt_datetime;
use crate::components::icons::Icon;
use crate::components::layout::Layout;
use crate::components::toast::{toast_error, toast_result};
use crate::i18n::{t, tf};
use crate::state::app;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_params_map, use_query_map};
use ruptime_core::{Incident, StatusPage, StatusPageGroup, StatusPageMonitor};

fn go(path: &str) {
    if let Some(w) = web_sys::window() {
        let _ = w.location().set_href(path);
    }
}

fn text_field(
    page: RwSignal<StatusPage>,
    id: &'static str,
    label: &'static str,
    get: fn(&StatusPage) -> String,
    set: fn(&mut StatusPage, String),
) -> impl IntoView {
    view! {
        <div class="my-3">
            <label for=id class="form-label">{move || t(label)}</label>
            <input id=id class="form-control" prop:value=move || page.with(get)
                on:input=move |ev| page.update(|p| set(p, event_target_value(&ev)))/>
        </div>
    }
}

fn area_field(
    page: RwSignal<StatusPage>,
    id: &'static str,
    label: &'static str,
    // i18n key of the help text under the field, "" for none.
    hint: &'static str,
    get: fn(&StatusPage) -> String,
    set: fn(&mut StatusPage, String),
) -> impl IntoView {
    view! {
        <div class="my-3">
            <label for=id class="form-label">{move || t(label)}</label>
            <textarea id=id class="form-control" rows="3" prop:value=move || page.with(get)
                on:input=move |ev| page.update(|p| set(p, event_target_value(&ev)))></textarea>
            {(!hint.is_empty()).then(|| view! { <div class="form-text">{move || t(hint)}</div> })}
        </div>
    }
}

fn switch(
    page: RwSignal<StatusPage>,
    id: &'static str,
    label: &'static str,
    get: fn(&StatusPage) -> bool,
    set: fn(&mut StatusPage, bool),
) -> impl IntoView {
    view! {
        <div class="my-3 form-check form-switch">
            <input id=id class="form-check-input" type="checkbox" prop:checked=move || page.with(get)
                on:change=move |ev| page.update(|p| set(p, event_target_checked(&ev)))/>
            <label class="form-check-label" for=id>{move || t(label)}</label>
        </div>
    }
}

fn opt(s: String) -> Option<String> {
    (!s.trim().is_empty()).then_some(s)
}

/// What is being dragged in the group list.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Drag {
    Group(usize),
    /// (group index, monitor index)
    Monitor(usize, usize),
}

/// Moves a monitor to position `to.1` of group `to.0`; a position past the end appends.
pub fn move_monitor(groups: &mut [StatusPageGroup], from: (usize, usize), to: (usize, usize)) {
    if to.0 >= groups.len()
        || groups
            .get(from.0)
            .is_none_or(|g| from.1 >= g.monitors.len())
    {
        return;
    }
    let m = groups[from.0].monitors.remove(from.1);
    let at = if from.0 == to.0 && from.1 < to.1 {
        to.1 - 1
    } else {
        to.1
    };
    let list = &mut groups[to.0].monitors;
    list.insert(at.min(list.len()), m);
}

pub fn move_group(groups: &mut Vec<StatusPageGroup>, from: usize, to: usize) {
    if from < groups.len() && to < groups.len() {
        let g = groups.remove(from);
        groups.insert(to, g);
    }
}

/// One step up or down (the buttons for keyboard users): within the group, then into the neighbouring group.
pub fn step_monitor(groups: &mut [StatusPageGroup], gi: usize, mi: usize, up: bool) {
    let len = groups.get(gi).map_or(0, |g| g.monitors.len());
    if mi >= len {
        return;
    }
    if up && mi > 0 {
        groups[gi].monitors.swap(mi, mi - 1);
    } else if up && gi > 0 {
        move_monitor(groups, (gi, mi), (gi - 1, usize::MAX));
    } else if !up && mi + 1 < len {
        groups[gi].monitors.swap(mi, mi + 1);
    } else if !up && gi + 1 < groups.len() {
        move_monitor(groups, (gi, mi), (gi + 1, 0));
    }
}

/// Firefox only starts a drag once the event carries data.
fn start_drag(ev: &web_sys::Event) {
    if let Ok(dt) = js_sys::Reflect::get(ev.as_ref(), &"dataTransfer".into()) {
        let _ = js_call(&dt, "setData", &["text/plain".into(), "".into()]);
    }
}

#[component]
pub fn StatusPageEdit() -> impl IntoView {
    view! { <Layout><Editor/></Layout> }
}

/// The default accent (`--primary`).
const DEFAULT_ACCENT: &str = "#5cdd8b";

/// Live preview of the page's look: theme, accent, header, description, groups and footer.
/// Custom CSS is left out, since it targets the whole page.
#[component]
fn Preview(page: RwSignal<StatusPage>) -> impl IntoView {
    let open = RwSignal::new(true);
    view! {
        <section class="sp-preview-wrap mb-4">
            <button type="button" class="btn btn-sm btn-outline mb-2" on:click=move |_| open.update(|o| *o = !*o)>
                {move || if open.get() { t("Hide preview") } else { t("Show preview") }}
            </button>
            <Show when=move || open.get()>
                <div class="sp-preview"
                    attr:data-theme=move || page.with(|p| (p.theme != "auto").then(|| p.theme.clone()))
                    style=move || page.with(|p| p.accent_color.clone().map(|c| format!("--primary:{c};--primary-text:{}", crate::pages::status_page::on_accent(&c))).unwrap_or_default())>
                    <div class="sp-preview-head">
                        <img src=move || page.with(|p| p.icon.clone().filter(|i| !i.is_empty()).unwrap_or_else(|| "/icon.svg".into())) alt="" width="32" height="32"/>
                        <strong>{move || page.with(|p| p.title.clone())}</strong>
                    </div>
                    {move || page.with(|p| p.description.clone()).filter(|d| !d.is_empty()).map(|d| view! {
                        <div class="sp-preview-desc markdown" inner_html=crate::components::admin::common::markdown_html(&d)></div>
                    })}
                    <div class="sp-preview-banner">{move || t("All Systems Operational")}</div>
                    {move || page.with(|p| p.groups.iter().take(3).map(|g| {
                        let names: Vec<String> = g.monitors.iter().take(3).map(|m| m.name.clone()).collect();
                        view! {
                            <div class="sp-preview-group">
                                <h5>{g.name.clone()}</h5>
                                {names.into_iter().map(|n| view! {
                                    <div class="sp-preview-row"><span>{n}</span><span class="sp-preview-beats"></span></div>
                                }).collect::<Vec<_>>()}
                            </div>
                        }
                    }).collect::<Vec<_>>())}
                    {move || page.with(|p| p.footer_text.clone()).filter(|f| !f.is_empty()).map(|f| view! {
                        <div class="sp-preview-foot markdown" inner_html=crate::components::admin::common::markdown_html(&f)></div>
                    })}
                </div>
            </Show>
        </section>
    }
}

#[component]
fn Editor() -> impl IntoView {
    let params = use_params_map();
    let slug = move || params.with_untracked(|p| p.get("slug")).unwrap_or_default();
    let page = RwSignal::new(StatusPage::default());
    let loaded = RwSignal::new(false);
    let incidents = RwSignal::new(Vec::<Incident>::new());
    let processing = RwSignal::new(false);
    let load_incidents = move || {
        let slug = slug();
        spawn_local(async move {
            match api::get::<Vec<Incident>>(&format!("/api/status-pages/{slug}/incidents")).await {
                Ok(i) => incidents.set(i),
                Err(e) => toast_error(e),
            }
        });
    };
    {
        let slug = slug();
        spawn_local(async move {
            match api::get::<StatusPage>(&format!("/api/status-pages/{slug}")).await {
                Ok(p) => {
                    page.set(p);
                    loaded.set(true);
                }
                Err(e) => toast_error(e),
            }
        });
    }
    load_incidents();

    let save = move |_| {
        let mut p = page.get_untracked();
        for (i, g) in p.groups.iter_mut().enumerate() {
            g.weight = i as i32 + 1;
        }
        let old = slug();
        processing.set(true);
        spawn_local(async move {
            let res = api::put::<_, StatusPage>(&format!("/api/status-pages/{old}"), &p).await;
            processing.set(false);
            if let Ok(saved) = toast_result(res, &t("Saved.")) {
                go(&format!("/status/{}", saved.slug));
            }
        });
    };
    let remove = move |_| {
        let old = slug();
        spawn_local(async move {
            if !confirm(t("deleteStatusPageMsg")).await {
                return;
            }
            if toast_result(
                api::delete(&format!("/api/status-pages/{old}")).await,
                &t("successDeleted"),
            )
            .is_ok()
            {
                go("/manage-status-page");
            }
        });
    };
    let analytics_type = move || page.with(|p| p.analytics_type.clone().unwrap_or_default());
    let drag = RwSignal::new(None::<Drag>);
    // Rows are rebuilt only when the number of groups changes, so typing into a field keeps its focus.
    let group_count = Memo::new(move |_| page.with(|p| p.groups.len()));
    let add_group = move |_| {
        page.update(|p| {
            let name = if p.groups.is_empty() {
                t("Services")
            } else {
                t("Untitled Group")
            };
            p.groups.insert(
                0,
                StatusPageGroup {
                    name,
                    ..Default::default()
                },
            );
        })
    };

    view! {
        <Show when=move || loaded.get() fallback=|| view! { <p>"…"</p> }>
            <div class="row status-page-edit">
                <aside class="col-lg-3 sidebar">
                    <h3>{move || t("Edit Status Page")}</h3>
                    {text_field(page, "sp-title", "Title", |p| p.title.clone(), |p, v| p.title = v)}
                    <div class="my-3">
                        <label for="sp-slug" class="form-label">{move || t("Slug")}</label>
                        <div class="input-group">
                            <span class="input-group-text">"/status/"</span>
                            <input id="sp-slug" class="form-control" prop:value=move || page.with(|p| p.slug.clone())
                                on:input=move |ev| page.update(|p| p.slug = event_target_value(&ev))/>
                        </div>
                    </div>
                    {area_field(page, "sp-description", "Description", "markdownSupported", |p| p.description.clone().unwrap_or_default(), |p, v| p.description = opt(v))}
                    {area_field(page, "sp-footer", "Footer Text", "markdownSupported", |p| p.footer_text.clone().unwrap_or_default(), |p, v| p.footer_text = opt(v))}
                    <div class="my-3">
                        <label for="sp-refresh" class="form-label">{move || t("Refresh Interval")}</label>
                        <input id="sp-refresh" type="number" min="300" class="form-control"
                            prop:value=move || page.with(|p| p.auto_refresh_interval.to_string())
                            on:input=move |ev| page.update(|p| p.auto_refresh_interval = event_target_value(&ev).parse().unwrap_or(300))/>
                        <div class="form-text">{move || tf("Refresh Interval Description", &[&page.with(|p| p.auto_refresh_interval.to_string())])}</div>
                    </div>
                    <div class="my-3">
                        <span class="form-label d-block">{move || t("Theme")}</span>
                        <div class="theme-presets" role="radiogroup" aria-label=move || t("Theme")>
                            {[("auto", "Auto"), ("light", "Light"), ("dark", "Dark"), ("contrast", "High contrast")].into_iter().map(|(v, label)| view! {
                                <button type="button" role="radio" class=format!("theme-preset {v}")
                                    aria-checked=move || page.with(|p| p.theme == v).to_string()
                                    class:on=move || page.with(|p| p.theme == v)
                                    on:click=move |_| page.update(|p| p.theme = v.into())>
                                    <span class="swatch"></span>{move || t(label)}
                                </button>
                            }).collect::<Vec<_>>()}
                        </div>
                    </div>
                    <div class="my-3">
                        <label for="sp-accent" class="form-label">{move || t("Accent colour")}</label>
                        <div class="d-flex align-items-center gap-2">
                            <input id="sp-accent" type="color" class="accent-input"
                                prop:value=move || page.with(|p| p.accent_color.clone().unwrap_or_else(|| DEFAULT_ACCENT.into()))
                                on:input=move |ev| page.update(|p| p.accent_color = Some(event_target_value(&ev)))/>
                            <code>{move || page.with(|p| p.accent_color.clone().unwrap_or_else(|| DEFAULT_ACCENT.into()))}</code>
                            <Show when=move || page.with(|p| p.accent_color.is_some())>
                                <button type="button" class="btn btn-sm btn-outline" on:click=move |_| page.update(|p| p.accent_color = None)>{move || t("Reset")}</button>
                            </Show>
                        </div>
                    </div>
                    {switch(page, "sp-published", "Published", |p| p.published, |p, v| p.published = v)}
                    {switch(page, "sp-tags", "Show Tags", |p| p.show_tags, |p, v| p.show_tags = v)}
                    {switch(page, "sp-powered", "Show Powered By", |p| p.show_powered_by, |p, v| p.show_powered_by = v)}
                    {switch(page, "sp-cert", "showCertificateExpiry", |p| p.show_certificate_expiry, |p, v| p.show_certificate_expiry = v)}
                    {switch(page, "sp-last-beat", "showOnlyLastHeartbeat", |p| p.show_only_last_heartbeat, |p, v| p.show_only_last_heartbeat = v)}
                    {switch(page, "sp-language", "Show language switcher", |p| p.show_language_switcher, |p, v| p.show_language_switcher = v)}
                    {area_field(page, "sp-domains", "Domain Names", "One domain per line, e.g. status.example.com", |p| p.domain_names.join("\n"), |p, v| {
                        p.domain_names = v.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
                    })}
                    <div class="my-3">
                        <label for="sp-analytics-type" class="form-label">{move || t("Analytics Type")}</label>
                        <select id="sp-analytics-type" class="form-select" prop:value=analytics_type
                            on:change=move |ev| page.update(|p| p.analytics_type = opt(event_target_value(&ev)))>
                            {move || {
                                let list = [("", t("None")), ("google", "Google".into()), ("umami", "Umami".into()),
                                    ("plausible", "Plausible".into()), ("matomo", "Matomo".into()), ("rybbit", "Rybbit".into())];
                                options(list.into_iter().map(|(v, l)| (v.to_string(), l)).collect(), Signal::derive(analytics_type))
                            }}
                        </select>
                    </div>
                    <Show when=move || !analytics_type().is_empty()>
                        {text_field(page, "sp-analytics-id", "Analytics ID", |p| p.analytics_id.clone().unwrap_or_default(), |p, v| p.analytics_id = opt(v))}
                    </Show>
                    // Google is the only provider that is not self-hostable.
                    <Show when=move || !matches!(analytics_type().as_str(), "" | "google")>
                        {text_field(page, "sp-analytics-url", "Analytics Script URL", |p| p.analytics_script_url.clone().unwrap_or_default(), |p, v| p.analytics_script_url = opt(v))}
                    </Show>
                    <div class="my-3">
                        <label for="sp-rss-title" class="form-label">{move || t("RSS Title")}</label>
                        <input id="sp-rss-title" class="form-control" prop:value=move || page.with(|p| p.rss_title.clone().unwrap_or_default())
                            on:input=move |ev| page.update(|p| p.rss_title = opt(event_target_value(&ev)))/>
                        <div class="form-text">{move || t("Leave blank to use status page title")}</div>
                    </div>
                    {area_field(page, "sp-css", "Custom CSS", "", |p| p.custom_css.clone().unwrap_or_default(), |p, v| p.custom_css = opt(v))}
                    <div class="my-3">
                        <label for="sp-icon" class="form-label">{move || t("Icon")}</label>
                        <div class="d-flex align-items-center gap-2">
                            {move || page.with(|p| p.icon.clone()).filter(|i| !i.is_empty()).map(|src| view! {
                                <img src=src alt="" width="48" height="48"/>
                                <button type="button" class="btn btn-sm btn-outline-danger" title=move || t("Remove")
                                    on:click=move |_| page.update(|p| p.icon = None)><Icon name="x"/></button>
                            })}
                            <input id="sp-icon" type="file" class="form-control" accept="image/*" on:change=move |ev| {
                                if let Some(f) = event_file(&ev) {
                                    spawn_local(async move {
                                        match read_file_data_url(f).await {
                                            Ok(url) => page.update(|p| p.icon = Some(url)),
                                            Err(e) => toast_error(e),
                                        }
                                    });
                                }
                            }/>
                        </div>
                    </div>
                    <div class="d-flex gap-2 my-4">
                        <button type="button" class="btn btn-primary" disabled=move || processing.get() on:click=save>{move || t("Save")}</button>
                        <button type="button" class="btn btn-danger" on:click=remove>{move || t("Delete")}</button>
                        <a class="btn btn-secondary" href=move || format!("/status/{}", slug())>{move || t("Cancel")}</a>
                    </div>
                </aside>
                <main class="col-lg-9">
                    <h1 class="title my-4">{move || page.with(|p| p.title.clone())}</h1>
                    <Preview page/>
                    <IncidentEditor slug=slug() incidents load=load_incidents/>
                    <div class="mb-4">
                        <button type="button" class="btn btn-primary" on:click=add_group>
                            <Icon name="plus"/> " " {move || t("Add Group")}
                        </button>
                    </div>
                    {move || page.with(|p| p.groups.is_empty()).then(|| view! { <div class="text-center">{t("statusPageNothing")}</div> })}
                    {move || (0..group_count.get()).map(|gi| group_editor(page, drag, group_count, gi)).collect_view()}
                </main>
            </div>
        </Show>
    }
}

fn group_editor(
    page: RwSignal<StatusPage>,
    drag: RwSignal<Option<Drag>>,
    group_count: Memo<usize>,
    gi: usize,
) -> impl IntoView {
    let used = move || {
        page.with(|p| {
            p.groups
                .iter()
                .flat_map(|g| g.monitors.iter().map(|m| m.monitor_id))
                .collect::<Vec<_>>()
        })
    };
    let options = move || {
        let used = used();
        let mut list: Vec<(i64, String)> = app().monitors.with(|m| {
            m.values()
                .filter(|m| !used.contains(&m.id))
                .map(|m| (m.id, m.name.clone()))
                .collect()
        });
        list.sort_by_key(|(_, n)| n.to_lowercase());
        list
    };
    let add_monitor = move |id: i64| {
        page.update(|p| {
            if let Some(g) = p.groups.get_mut(gi) {
                g.monitors.push(StatusPageMonitor {
                    monitor_id: id,
                    name: app().monitor_name(id),
                    ..Default::default()
                });
            }
        })
    };
    let swap = move |to: usize| page.update(|p| p.groups.swap(gi, to));
    // Monitor rows are rebuilt only when the group's monitors change, not on every edit of the page.
    let ids = Memo::new(move |_| {
        page.with(|p| {
            p.groups
                .get(gi)
                .map(|g| g.monitors.iter().map(|m| m.monitor_id).collect::<Vec<_>>())
                .unwrap_or_default()
        })
    });
    // Drop on a monitor row inserts before it; a drop elsewhere in the group appends.
    let drop_at = move |mi: Option<usize>| {
        match drag.get_untracked() {
            Some(Drag::Monitor(fg, fm)) => page
                .update(|p| move_monitor(&mut p.groups, (fg, fm), (gi, mi.unwrap_or(usize::MAX)))),
            Some(Drag::Group(fg)) => page.update(|p| move_group(&mut p.groups, fg, gi)),
            None => {}
        }
        drag.set(None);
    };
    // Comparisons stay out of the view: the macro would read `>` as the end of a tag.
    let last_group = move || gi + 1 == group_count.get();
    let allow_drop = move |ev: &web_sys::Event| {
        if drag.get_untracked().is_some() {
            ev.prevent_default();
        }
    };
    view! {
        <div class="mb-5 group-list shadow-box p-3"
            on:dragover=move |ev| allow_drop(&ev)
            on:drop=move |ev| { ev.prevent_default(); drop_at(None) }>
            <div class="d-flex align-items-center gap-2 mb-3">
                <span class="drag-handle" draggable="true" title=move || t("Drag to reorder") aria-hidden="true"
                    on:dragstart=move |ev| { drag.set(Some(Drag::Group(gi))); start_drag(&ev) }
                    on:dragend=move |_| drag.set(None)>"⠿"</span>
                <input class="form-control group-title" aria-label=move || t("Group Name")
                    prop:value=move || page.with(|p| p.groups.get(gi).map(|g| g.name.clone()).unwrap_or_default())
                    on:input=move |ev| page.update(|p| if let Some(g) = p.groups.get_mut(gi) { g.name = event_target_value(&ev) })/>
                <button type="button" class="btn btn-sm btn-outline-secondary" title=move || t("Move Up") disabled=gi == 0
                    on:click=move |_| swap(gi - 1)><Icon name="arrow-up"/></button>
                <button type="button" class="btn btn-sm btn-outline-secondary" title=move || t("Move Down") disabled=last_group
                    on:click=move |_| swap(gi + 1)><Icon name="chevron-down"/></button>
                <button type="button" class="btn btn-sm btn-outline-danger" title=move || t("Remove Group")
                    on:click=move |_| page.update(|p| { p.groups.remove(gi); })><Icon name="trash"/></button>
            </div>
            {move || {
                let ids = ids.get();
                let count = ids.len();
                ids.into_iter().enumerate().map(|(mi, id)| {
                    let with = move |f: fn(&StatusPageMonitor) -> String| {
                        page.with(|p| p.groups.get(gi).and_then(|g| g.monitors.get(mi)).map(f).unwrap_or_default())
                    };
                    let set = move |f: &dyn Fn(&mut StatusPageMonitor)| {
                        page.update(|p| if let Some(m) = p.groups.get_mut(gi).and_then(|g| g.monitors.get_mut(mi)) { f(m) })
                    };
                    let send_url = move || page.with(|p| p.groups.get(gi).and_then(|g| g.monitors.get(mi)).is_some_and(|m| m.send_url));
                    // Untracked: a tracked read here would rebuild the rows on every edit.
                    let name = page
                        .with_untracked(|p| p.groups.get(gi).and_then(|g| g.monitors.get(mi)).map(|m| m.name.clone()))
                        .filter(|n| !n.is_empty())
                        .unwrap_or_else(|| app().monitor_name(id));
                    let is_last = mi + 1 == count;
                    let step = move |up: bool| page.update(|p| step_monitor(&mut p.groups, gi, mi, up));
                    view! {
                        <div class="item py-1"
                            on:dragover=move |ev| allow_drop(&ev)
                            on:drop=move |ev| { ev.prevent_default(); ev.stop_propagation(); drop_at(Some(mi)) }>
                            <div class="d-flex align-items-center gap-2">
                                <span class="drag-handle" draggable="true" title=move || t("Drag to reorder") aria-hidden="true"
                                    on:dragstart=move |ev| { ev.stop_propagation(); drag.set(Some(Drag::Monitor(gi, mi))); start_drag(&ev) }
                                    on:dragend=move |_| drag.set(None)>"⠿"</span>
                                <span class="flex-grow-1">{name}</span>
                                <label class="form-check form-check-inline mb-0" title=move || t("Show Clickable Link Description")>
                                    <input type="checkbox" class="form-check-input" prop:checked=send_url
                                        on:change=move |ev| { let on = event_target_checked(&ev); set(&|m| m.send_url = on) }/>
                                    {move || t("Show Clickable Link")}
                                </label>
                                <button type="button" class="btn btn-sm btn-outline-secondary" title=move || t("Move Up")
                                    disabled=gi == 0 && mi == 0 on:click=move |_| step(true)><Icon name="arrow-up"/></button>
                                <button type="button" class="btn btn-sm btn-outline-secondary" title=move || t("Move Down")
                                    disabled=move || is_last && last_group() on:click=move |_| step(false)><Icon name="chevron-down"/></button>
                                <button type="button" class="btn btn-sm btn-outline-danger" title=move || t("Remove")
                                    on:click=move |_| page.update(|p| if let Some(g) = p.groups.get_mut(gi) { g.monitors.remove(mi); })>
                                    <Icon name="x"/>
                                </button>
                            </div>
                            <Show when=send_url>
                                <div class="mt-1 mb-2 ms-4">
                                    <input type="url" class="form-control form-control-sm" placeholder=move || t("Custom URL") aria-label=move || t("Custom URL")
                                        prop:value=move || with(|m| m.custom_url.clone().unwrap_or_default())
                                        on:input=move |ev| { let v = opt(event_target_value(&ev)); set(&|m| m.custom_url = v.clone()) }/>
                                    <div class="form-text">{move || t("customUrlDescription")}</div>
                                </div>
                            </Show>
                        </div>
                    }
                }).collect_view()
            }}
            <select class="form-select mt-2" aria-label=move || t("Add a monitor") prop:value=""
                on:change=move |ev| if let Ok(id) = event_target_value(&ev).parse() {
                    add_monitor(id);
                    // Back to the placeholder once the chosen option is gone (else the browser picks a neighbour).
                    let el = event_target::<web_sys::HtmlSelectElement>(&ev);
                    set_timeout(move || el.set_value(""), std::time::Duration::ZERO);
                }>
                <option value="">{move || t("Add a monitor")}</option>
                {move || options().into_iter().map(|(id, name)| view! { <option value=id.to_string()>{name}</option> }).collect_view()}
            </select>
        </div>
    }
}

const STYLES: [&str; 6] = ["info", "warning", "danger", "primary", "light", "dark"];

#[component]
fn IncidentEditor(
    slug: String,
    incidents: RwSignal<Vec<Incident>>,
    load: impl Fn() + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let slug = StoredValue::new(slug);
    // A recovery mail's "Write up this outage" link opens a draft (saved only by Post).
    let q = use_query_map().get_untracked();
    let edit = RwSignal::new(q.get("writeupTitle").map(|title| Incident {
        title,
        content: q.get("writeupContent").unwrap_or_default(),
        style: "warning".into(),
        ..Default::default()
    }));
    let post = move |_| {
        let Some(i) = edit.get_untracked() else {
            return;
        };
        if i.title.trim().is_empty() || i.content.trim().is_empty() {
            toast_error(t("Please input title and content"));
            return;
        }
        spawn_local(async move {
            let res = if i.id == 0 {
                api::post::<_, Incident>(
                    &format!("/api/status-pages/{}/incidents", slug.get_value()),
                    &i,
                )
                .await
            } else {
                api::put::<_, Incident>(&format!("/api/incidents/{}", i.id), &i).await
            };
            if toast_result(res, &t("Saved.")).is_ok() {
                edit.set(None);
                load();
            }
        });
    };
    let act = move |id: i64, what: &'static str| {
        spawn_local(async move {
            let res = match what {
                "delete" => {
                    if !confirm(t("deleteIncidentMsg")).await {
                        return;
                    }
                    api::delete(&format!("/api/incidents/{id}")).await
                }
                // Upstream unpins every pinned incident of the page at once.
                "unpin" => {
                    let url = format!("/api/status-pages/{}/incidents/unpin", slug.get_value());
                    api::post::<_, ()>(&url, &()).await
                }
                _ => api::post::<_, ()>(&format!("/api/incidents/{id}/{what}"), &()).await,
            };
            if toast_result(res, &t("Saved.")).is_ok() {
                load();
            }
        })
    };
    let field = move |f: fn(&mut Incident, String)| {
        move |ev: leptos::ev::Event| {
            edit.update(|i| {
                if let Some(i) = i {
                    f(i, event_target_value(&ev))
                }
            })
        }
    };
    view! {
        <div class="mb-4">
            <Show when=move || edit.with(Option::is_none)>
                <button type="button" class="btn btn-primary me-2"
                    on:click=move |_| edit.set(Some(Incident { style: "primary".into(), pin: true, ..Default::default() }))>
                    {move || t("Create Incident")}
                </button>
            </Show>
            {move || edit.get().map(|i| view! {
                <div class=format!("shadow-box alert p-4 my-3 incident bg-{}", i.style)>
                    <input class="form-control mb-2" placeholder=t("Title") prop:value=i.title.clone() on:input=field(|i, v| i.title = v)/>
                    <textarea class="form-control mb-2" rows="4" placeholder=t("Content") prop:value=i.content.clone()
                        on:input=field(|i, v| i.content = v)></textarea>
                    <div class="form-text mb-2">{t("markdownSupported")}</div>
                    <div class="d-flex gap-2 align-items-center">
                        <label for="incident-style">{t("Style")}</label>
                        <select id="incident-style" class="form-select w-auto" prop:value=i.style.clone() on:change=field(|i, v| i.style = v)>
                            {options(STYLES.iter().map(|s| ((*s).to_string(), t(s))).collect(), Signal::derive(move || edit.with(|e| e.as_ref().map(|e| e.style.clone()).unwrap_or_default())))}
                        </select>
                        <button type="button" class="btn btn-light" on:click=post>{t("Post")}</button>
                        <button type="button" class="btn btn-light" on:click=move |_| edit.set(None)>{t("Cancel")}</button>
                    </div>
                </div>
            })}
            {move || incidents.get().into_iter().filter(|i| !i.resolved).map(|i| {
                let id = i.id;
                let ic = i.clone();
                view! {
                    <div class=format!("shadow-box alert p-3 my-3 incident bg-{}", i.style)>
                        <h4 class="alert-heading">{i.title.clone()}</h4>
                        <div class="content"><PlainText text=i.content.clone()/></div>
                        <div class="date small mt-2">{i.created_date.map(|d| fmt_datetime(&d))}</div>
                        <div class="mt-2 d-flex gap-2">
                            <button type="button" class="btn btn-light btn-sm" on:click=move |_| edit.set(Some(ic.clone()))>{t("Edit")}</button>
                            {i.pin.then(|| view! { <button type="button" class="btn btn-light btn-sm" on:click=move |_| act(id, "unpin")>{t("Unpin")}</button> })}
                            <button type="button" class="btn btn-light btn-sm" on:click=move |_| act(id, "resolve")>{t("Resolve")}</button>
                            <button type="button" class="btn btn-light btn-sm" on:click=move |_| act(id, "delete")>{t("Delete")}</button>
                        </div>
                    </div>
                }
            }).collect_view()}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn groups(spec: &[&[i64]]) -> Vec<StatusPageGroup> {
        spec.iter()
            .map(|ids| StatusPageGroup {
                monitors: ids
                    .iter()
                    .map(|id| StatusPageMonitor {
                        monitor_id: *id,
                        ..Default::default()
                    })
                    .collect(),
                ..Default::default()
            })
            .collect()
    }

    fn ids(g: &[StatusPageGroup]) -> Vec<Vec<i64>> {
        g.iter()
            .map(|g| g.monitors.iter().map(|m| m.monitor_id).collect())
            .collect()
    }

    #[test]
    fn monitors_move_within_and_between_groups() {
        let mut g = groups(&[&[1, 2, 3], &[4]]);
        move_monitor(&mut g, (0, 0), (0, 2));
        assert_eq!(ids(&g), [vec![2, 1, 3], vec![4]]);
        move_monitor(&mut g, (0, 2), (0, 0));
        assert_eq!(ids(&g), [vec![3, 2, 1], vec![4]]);
        move_monitor(&mut g, (0, 1), (1, 0));
        assert_eq!(ids(&g), [vec![3, 1], vec![2, 4]]);
        move_monitor(&mut g, (1, 0), (0, usize::MAX));
        assert_eq!(ids(&g), [vec![3, 1, 2], vec![4]]);
        // Out-of-range sources and targets change nothing.
        move_monitor(&mut g, (0, 9), (1, 0));
        move_monitor(&mut g, (5, 0), (1, 0));
        move_monitor(&mut g, (0, 0), (5, 0));
        assert_eq!(ids(&g), [vec![3, 1, 2], vec![4]]);
    }

    #[test]
    fn steps_cross_group_borders() {
        let mut g = groups(&[&[1, 2], &[3]]);
        step_monitor(&mut g, 0, 0, true);
        assert_eq!(ids(&g), [vec![1, 2], vec![3]]);
        step_monitor(&mut g, 0, 0, false);
        assert_eq!(ids(&g), [vec![2, 1], vec![3]]);
        step_monitor(&mut g, 0, 1, false);
        assert_eq!(ids(&g), [vec![2], vec![1, 3]]);
        step_monitor(&mut g, 1, 0, true);
        assert_eq!(ids(&g), [vec![2, 1], vec![3]]);
        step_monitor(&mut g, 1, 0, false);
        assert_eq!(ids(&g), [vec![2, 1], vec![3]]);
    }

    #[test]
    fn groups_move() {
        let mut g = groups(&[&[1], &[2], &[3]]);
        move_group(&mut g, 0, 2);
        assert_eq!(ids(&g), [vec![2], vec![3], vec![1]]);
        move_group(&mut g, 2, 9);
        assert_eq!(ids(&g), [vec![2], vec![3], vec![1]]);
    }
}
