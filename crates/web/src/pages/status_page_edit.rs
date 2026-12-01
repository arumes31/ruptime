//! Status page editor /status/:slug/edit (upstream pages/StatusPage.vue edit mode + IncidentEditForm).
//! OWNER: web-admin agent.
use crate::api;
use crate::components::admin::common::{event_file, options, read_file_data_url, static_options};
use crate::components::confirm::confirm;
use crate::components::format::fmt_datetime;
use crate::components::icons::Icon;
use crate::components::layout::Layout;
use crate::components::toast::{toast_error, toast_result};
use crate::i18n::{t, tf};
use crate::state::app;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_params_map;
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
    get: fn(&StatusPage) -> String,
    set: fn(&mut StatusPage, String),
) -> impl IntoView {
    view! {
        <div class="my-3">
            <label for=id class="form-label">{move || t(label)}</label>
            <textarea id=id class="form-control" rows="3" prop:value=move || page.with(get)
                on:input=move |ev| page.update(|p| set(p, event_target_value(&ev)))></textarea>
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

#[component]
pub fn StatusPageEdit() -> impl IntoView {
    view! { <Layout><Editor/></Layout> }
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
                &t("Deleted."),
            )
            .is_ok()
            {
                go("/manage-status-page");
            }
        });
    };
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
                    {area_field(page, "sp-description", "Description", |p| p.description.clone().unwrap_or_default(), |p, v| p.description = opt(v))}
                    {area_field(page, "sp-footer", "Footer Text", |p| p.footer_text.clone().unwrap_or_default(), |p, v| p.footer_text = opt(v))}
                    <div class="my-3">
                        <label for="sp-refresh" class="form-label">{move || t("Refresh Interval")}</label>
                        <input id="sp-refresh" type="number" min="300" class="form-control"
                            prop:value=move || page.with(|p| p.auto_refresh_interval.to_string())
                            on:input=move |ev| page.update(|p| p.auto_refresh_interval = event_target_value(&ev).parse().unwrap_or(300))/>
                        <div class="form-text">{move || tf("Refresh Interval Description", &[&page.with(|p| p.auto_refresh_interval.to_string())])}</div>
                    </div>
                    <div class="my-3">
                        <label for="sp-theme" class="form-label">{move || t("Theme")}</label>
                        <select id="sp-theme" class="form-select" prop:value=move || page.with(|p| p.theme.clone())
                            on:change=move |ev| page.update(|p| p.theme = event_target_value(&ev))>
                            {move || options(static_options(&[("auto", "Auto"), ("light", "Light"), ("dark", "Dark")]), Signal::derive(move || page.with(|p| p.theme.clone())))}
                        </select>
                    </div>
                    {switch(page, "sp-published", "Published", |p| p.published, |p, v| p.published = v)}
                    {switch(page, "sp-tags", "Show Tags", |p| p.show_tags, |p, v| p.show_tags = v)}
                    {switch(page, "sp-powered", "Show Powered By", |p| p.show_powered_by, |p, v| p.show_powered_by = v)}
                    {switch(page, "sp-cert", "showCertificateExpiry", |p| p.show_certificate_expiry, |p, v| p.show_certificate_expiry = v)}
                    {area_field(page, "sp-domains", "Domain Names", |p| p.domain_names.join("\n"), |p, v| {
                        p.domain_names = v.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect();
                    })}
                    <div class="form-text mb-3">"One domain per line, e.g. status.example.com"</div>
                    {text_field(page, "sp-ga", "Google Analytics ID", |p| p.google_analytics_id.clone().unwrap_or_default(), |p, v| p.google_analytics_id = opt(v))}
                    {area_field(page, "sp-css", "Custom CSS", |p| p.custom_css.clone().unwrap_or_default(), |p, v| p.custom_css = opt(v))}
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
                    <IncidentEditor slug=slug() incidents load=load_incidents/>
                    <div class="mb-4">
                        <button type="button" class="btn btn-primary" on:click=add_group>
                            <Icon name="plus"/> " " {move || t("Add Group")}
                        </button>
                    </div>
                    {move || page.with(|p| p.groups.is_empty()).then(|| view! { <div class="text-center">{t("statusPageNothing")}</div> })}
                    {move || (0..page.with(|p| p.groups.len())).map(|gi| group_editor(page, gi)).collect_view()}
                </main>
            </div>
        </Show>
    }
}

fn group_editor(page: RwSignal<StatusPage>, gi: usize) -> impl IntoView {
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
    view! {
        <div class="mb-5 group-list shadow-box p-3">
            <div class="d-flex align-items-center gap-2 mb-3">
                <input class="form-control group-title" aria-label="Group name"
                    prop:value=move || page.with(|p| p.groups.get(gi).map(|g| g.name.clone()).unwrap_or_default())
                    on:input=move |ev| page.update(|p| if let Some(g) = p.groups.get_mut(gi) { g.name = event_target_value(&ev) })/>
                <button type="button" class="btn btn-sm btn-outline-secondary" title=move || t("Move Up") disabled=gi == 0
                    on:click=move |_| swap(gi - 1)><Icon name="arrow-up"/></button>
                <button type="button" class="btn btn-sm btn-outline-secondary" title=move || t("Move Down") disabled=move || gi + 1 >= page.with(|p| p.groups.len())
                    on:click=move |_| swap(gi + 1)><Icon name="chevron-down"/></button>
                <button type="button" class="btn btn-sm btn-outline-danger" title=move || t("Remove Group")
                    on:click=move |_| page.update(|p| { p.groups.remove(gi); })><Icon name="trash"/></button>
            </div>
            {move || page.with(|p| p.groups.get(gi).map(|g| g.monitors.clone()).unwrap_or_default()).into_iter().enumerate().map(|(mi, m)| view! {
                <div class="item d-flex align-items-center gap-2 py-1">
                    <span class="flex-grow-1">{if m.name.is_empty() { app().monitor_name(m.monitor_id) } else { m.name.clone() }}</span>
                    <label class="form-check form-check-inline mb-0" title=move || t("Show Clickable Link Description")>
                        <input type="checkbox" class="form-check-input" prop:checked=m.send_url
                            on:change=move |ev| page.update(|p| if let Some(m) = p.groups.get_mut(gi).and_then(|g| g.monitors.get_mut(mi)) {
                                m.send_url = event_target_checked(&ev)
                            })/>
                        {move || t("Show Clickable Link")}
                    </label>
                    <button type="button" class="btn btn-sm btn-outline-danger" title=move || t("Remove")
                        on:click=move |_| page.update(|p| if let Some(g) = p.groups.get_mut(gi) { g.monitors.remove(mi); })>
                        <Icon name="x"/>
                    </button>
                </div>
            }).collect_view()}
            <select class="form-select mt-2" aria-label="Add a monitor" prop:value=""
                on:change=move |ev| if let Ok(id) = event_target_value(&ev).parse() { add_monitor(id) }>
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
    let edit = RwSignal::new(None::<Incident>);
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
                    <div class="d-flex gap-2 align-items-center">
                        <label for="incident-style">{t("Style")}</label>
                        <select id="incident-style" class="form-select w-auto" prop:value=i.style.clone() on:change=field(|i, v| i.style = v)>
                            {options(STYLES.iter().map(|s| ((*s).to_string(), (*s).to_string())).collect(), Signal::derive(move || edit.with(|e| e.as_ref().map(|e| e.style.clone()).unwrap_or_default())))}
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
                        <div style="white-space: pre-wrap">{i.content.clone()}</div>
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
