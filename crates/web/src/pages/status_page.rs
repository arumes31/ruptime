//! Public status page /status/:slug, no login needed (upstream pages/StatusPage.vue, view mode).
//! OWNER: web-admin agent.
use std::time::Duration;

use wasm_bindgen::JsCast;

use crate::api;
use crate::components::admin::common::{Overall, PlainText, overall_status};
use crate::components::format::fmt_datetime;
use crate::components::heartbeat_bar::HeartbeatBar;
use crate::components::icons::Icon;
use crate::components::status_badge::StatusBadge;
use crate::components::tags::TagBadge;
use crate::components::uptime::Uptime;
use crate::i18n::{t, tf, tn};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_location, use_navigate, use_params_map};
use ruptime_core::{
    AuthStatus, Incident, Maintenance, PublicStatusPage, StatusPage as Config,
    StatusPageHeartbeats, StatusPageMonitor,
};
use serde::Deserialize;

/// `GET /api/status-page/:slug/incident-history?cursor=` (upstream status-page-router.js).
#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct IncidentHistory {
    incidents: Vec<Incident>,
    next_cursor: Option<String>,
    has_more: bool,
}

/// Past incidents (all but the active pinned ones, which are shown on top) grouped by `day`, in list order
/// (upstream StatusPage.vue `groupedIncidentHistory`).
fn group_past(
    list: &[Incident],
    day: impl Fn(&Incident) -> String,
) -> Vec<(String, Vec<Incident>)> {
    let mut groups: Vec<(String, Vec<Incident>)> = Vec::new();
    for i in list.iter().filter(|i| !(i.pin && !i.resolved)) {
        let key = day(i);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(i.clone()),
            None => groups.push((key, vec![i.clone()])),
        }
    }
    groups
}

/// "December 8, 2025" in the UI language (upstream `formatDateKey`).
fn day_key(i: &Incident) -> String {
    let Some(d) = i.created_date else {
        return t("Unknown");
    };
    let date = js_sys::Date::new(&wasm_bindgen::JsValue::from_f64(d.timestamp_millis() as f64));
    let opts = js_sys::Object::new();
    for (k, v) in [("year", "numeric"), ("month", "long"), ("day", "numeric")] {
        let _ = js_sys::Reflect::set(&opts, &k.into(), &v.into());
    }
    date.to_locale_date_string(&crate::i18n::locale(), &opts)
        .into()
}

fn set_document_theme(theme: &str, accent: Option<&str>) {
    if let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element())
    {
        let _ = match theme {
            "light" | "dark" | "contrast" => el.set_attribute("data-theme", theme),
            _ => el.remove_attribute("data-theme"),
        };
        // The server only stores "#rrggbb" accents; text on them is black or white by luminance.
        let style = el.unchecked_ref::<web_sys::HtmlElement>().style();
        match accent {
            Some(c) => {
                let _ = style.set_property("--primary", c);
                let _ = style.set_property("--primary-text", on_accent(c));
                // a custom accent also colours links and green text
                let _ = style.set_property("--primary-fg", c);
            }
            None => {
                let _ = style.remove_property("--primary");
                let _ = style.remove_property("--primary-text");
                let _ = style.remove_property("--primary-fg");
            }
        }
    }
}

/// Readable text colour on a "#rrggbb" background: the one with the higher WCAG contrast.
pub(crate) fn on_accent(c: &str) -> &'static str {
    let lin = |i: usize| {
        let v =
            f64::from(u8::from_str_radix(c.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0)) / 255.0;
        if v <= 0.040_45 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    let l = 0.2126 * lin(1) + 0.7152 * lin(3) + 0.0722 * lin(5);
    // Contrast with white (L 1.0) against contrast with near-black text (L ~0.02).
    if (1.05) / (l + 0.05) >= (l + 0.05) / 0.07 {
        "#ffffff"
    } else {
        "#0b2e17"
    }
}

fn set_title(title: &str) {
    if let Some(d) = web_sys::window().and_then(|w| w.document()) {
        d.set_title(title);
    }
}

fn document() -> Option<web_sys::Document> {
    web_sys::window().and_then(|w| w.document())
}

/// Points the favicon links at the page icon and adds the page's manifest; `restore_head` undoes it.
fn apply_head(slug: &str, icon: Option<&str>) {
    let Some(doc) = document() else { return };
    if let Some(icon) = icon.filter(|i| !i.is_empty()) {
        while let Ok(Some(el)) = doc.query_selector("link[rel='icon']:not([data-sp])") {
            let _ = el.set_attribute("data-sp", &el.get_attribute("href").unwrap_or_default());
            if let Some(ty) = el.get_attribute("type") {
                // The page icon is not necessarily of the default icon's type.
                let _ = el.set_attribute("data-sp-type", &ty);
                let _ = el.remove_attribute("type");
            }
            let _ = el.set_attribute("href", icon);
        }
    }
    let manifest = format!("/api/status-page/{slug}/manifest.json");
    match doc.query_selector("link[rel='manifest']") {
        Ok(Some(el)) => {
            let _ = el.set_attribute("href", &manifest);
        }
        _ => {
            if let (Ok(el), Ok(Some(head))) =
                (doc.create_element("link"), doc.query_selector("head"))
            {
                let _ = el.set_attribute("rel", "manifest");
                let _ = el.set_attribute("href", &manifest);
                let _ = el.set_attribute("data-sp", "");
                let _ = head.append_child(&el);
            }
        }
    }
}

fn restore_head() {
    let Some(doc) = document() else { return };
    while let Ok(Some(el)) = doc.query_selector("link[data-sp]") {
        if el.get_attribute("rel").as_deref() == Some("manifest") {
            el.remove();
            continue;
        }
        let _ = el.set_attribute("href", &el.get_attribute("data-sp").unwrap_or_default());
        if let Some(ty) = el.get_attribute("data-sp-type") {
            let _ = el.set_attribute("type", &ty);
        }
        let _ = el.remove_attribute("data-sp");
        let _ = el.remove_attribute("data-sp-type");
    }
}

/// `window.preloadData` of the server-rendered page (same JSON as `GET /api/status-page/:slug`), used once
/// instead of the first fetch when it is for `slug` (upstream StatusPage.vue).
fn take_preload(slug: &str) -> Option<PublicStatusPage> {
    let w = web_sys::window()?;
    let key = wasm_bindgen::JsValue::from_str("preloadData");
    let v = js_sys::Reflect::get(&w, &key)
        .ok()
        .filter(|v| v.is_object())?;
    let _ = js_sys::Reflect::delete_property(&w, &key);
    let json: String = js_sys::JSON::stringify(&v).ok()?.into();
    serde_json::from_str::<PublicStatusPage>(&json)
        .ok()
        .filter(|p| p.config.slug == slug)
}

/// One `<script>` element of an analytics snippet.
#[derive(Debug, PartialEq, Default)]
pub struct Script {
    pub src: Option<String>,
    pub attrs: Vec<(&'static str, String)>,
    pub body: Option<String>,
}

/// The analytics snippet of a page as script elements (upstream server/analytics/*.js); empty when the
/// configuration is incomplete. Values go into JS as JSON string literals.
pub fn analytics_scripts(cfg: &Config) -> Vec<Script> {
    let clean = |s: &Option<String>| {
        s.as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
    };
    let Some(id) = clean(&cfg.analytics_id) else {
        return vec![];
    };
    let url = clean(&cfg.analytics_script_url);
    let js = |s: &str| serde_json::to_string(s).unwrap_or_else(|_| "\"\"".into());
    let hosted = |id_attr: &'static str| {
        url.clone()
            .map(|u| {
                vec![Script {
                    src: Some(u),
                    attrs: vec![("defer", String::new()), (id_attr, id.clone())],
                    body: None,
                }]
            })
            .unwrap_or_default()
    };
    match cfg.analytics_type.as_deref() {
        Some("google") => vec![
            Script {
                src: Some(format!("https://www.googletagmanager.com/gtag/js?id={id}")),
                attrs: vec![("async", String::new())],
                body: None,
            },
            Script {
                body: Some(format!(
                    "window.dataLayer = window.dataLayer || []; function gtag(){{dataLayer.push(arguments);}} gtag('js', new Date());gtag('config', {});",
                    js(&id)
                )),
                ..Default::default()
            },
        ],
        Some("umami") => hosted("data-website-id"),
        Some("plausible") => hosted("data-domain"),
        Some("rybbit") => hosted("data-site-id"),
        Some("matomo") => url
            .map(|u| {
                vec![
                    Script {
                        body: Some(format!(
                            "var _paq = window._paq = window._paq || []; _paq.push(['trackPageView']); _paq.push(['enableLinkTracking']); _paq.push(['setTrackerUrl', {}]); _paq.push(['setSiteId', {}]);",
                            js(&format!("//{u}/matomo.php")),
                            js(&id)
                        )),
                        ..Default::default()
                    },
                    Script {
                        src: Some(format!("//{u}/matomo.js")),
                        attrs: vec![("async", String::new())],
                        body: None,
                    },
                ]
            })
            .unwrap_or_default(),
        _ => vec![],
    }
}

/// Adds the analytics snippet once; the server-rendered page already carries it (id `ruptime-analytics`).
fn inject_analytics(cfg: &Config) {
    let Some(doc) = document() else { return };
    if doc.get_element_by_id("ruptime-analytics").is_some() {
        return;
    }
    let Ok(Some(head)) = doc.query_selector("head") else {
        return;
    };
    for (i, s) in analytics_scripts(cfg).into_iter().enumerate() {
        let Ok(el) = doc.create_element("script") else {
            continue;
        };
        if i == 0 {
            el.set_id("ruptime-analytics");
        }
        if let Some(src) = &s.src {
            let _ = el.set_attribute("src", src);
        }
        for (k, v) in &s.attrs {
            let _ = el.set_attribute(k, v);
        }
        if let Some(body) = &s.body {
            el.set_text_content(Some(body));
        }
        let _ = head.append_child(&el);
    }
}

/// Group ids in the `collapse=` pairs of a query string (upstream PublicGroupList.getCollapsedList).
pub fn collapsed_ids(search: &str) -> Vec<String> {
    search
        .trim_start_matches('?')
        .split('&')
        .filter_map(|p| p.strip_prefix("collapse="))
        .map(String::from)
        .collect()
}

/// The query string ("" or "?…") with `id` toggled in the collapse list; other pairs are kept.
pub fn toggle_collapsed(search: &str, id: &str) -> String {
    let own = format!("collapse={id}");
    let mut pairs: Vec<&str> = search
        .trim_start_matches('?')
        .split('&')
        .filter(|p| !p.is_empty())
        .collect();
    let before = pairs.len();
    pairs.retain(|p| *p != own);
    if pairs.len() == before {
        pairs.push(&own);
    }
    if pairs.is_empty() {
        String::new()
    } else {
        format!("?{}", pairs.join("&"))
    }
}

#[component]
pub fn StatusPage() -> impl IntoView {
    let params = use_params_map();
    // /status and /status-page show the page with slug "default".
    let slug = move || {
        params
            .with(|p| p.get("slug"))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "default".into())
    };
    let location = use_location();
    let (pathname, search) = (location.pathname, location.search);
    let navigate = StoredValue::new_local(use_navigate());
    let page = RwSignal::new(None::<PublicStatusPage>);
    let beats = RwSignal::new(StatusPageHeartbeats::default());
    let error = RwSignal::new(None::<String>);
    let elapsed = RwSignal::new(0i64);
    let last_update = RwSignal::new(chrono::Utc::now());
    let logged_in = RwSignal::new(false);
    spawn_local(async move {
        if let Ok(a) = api::get::<AuthStatus>("/api/auth/status").await {
            logged_in.set(a.logged_in);
        }
    });

    let load = move || {
        let slug = slug();
        spawn_local(async move {
            let (page_url, beats_url) = (
                format!("/api/status-page/{slug}"),
                format!("/api/status-page/heartbeat/{slug}"),
            );
            let preload = take_preload(&slug);
            let page_fut = async {
                match preload {
                    Some(p) => Ok(p),
                    None => api::get::<PublicStatusPage>(&page_url).await,
                }
            };
            let (p, hb) = futures::join!(page_fut, api::get::<StatusPageHeartbeats>(&beats_url));
            match p {
                Ok(p) => {
                    set_title(&p.config.title);
                    set_document_theme(&p.config.theme, p.config.accent_color.as_deref());
                    apply_head(&slug, p.config.icon.as_deref());
                    inject_analytics(&p.config);
                    page.set(Some(p));
                    error.set(None);
                }
                Err(e) => error.set(Some(e)),
            }
            if let Ok(hb) = hb {
                beats.set(hb);
            }
            last_update.set(chrono::Utc::now());
        });
    };
    Effect::new(move |_| load());

    let history = RwSignal::new(Vec::<Incident>::new());
    let history_cursor = RwSignal::new(None::<String>);
    let history_more = RwSignal::new(false);
    let history_loading = RwSignal::new(false);
    let load_history = move |slug: String, cursor: Option<String>| {
        history_loading.set(true);
        spawn_local(async move {
            let url = match &cursor {
                Some(c) => format!(
                    "/api/status-page/{slug}/incident-history?cursor={}",
                    js_sys::encode_uri_component(c)
                ),
                None => format!("/api/status-page/{slug}/incident-history"),
            };
            let res = api::get::<IncidentHistory>(&url).await;
            history_loading.set(false);
            if let Ok(h) = res {
                if cursor.is_some() {
                    history.update(|v| v.extend(h.incidents));
                } else {
                    history.set(h.incidents);
                }
                history_cursor.set(h.next_cursor);
                history_more.set(h.has_more);
            }
        });
    };
    Effect::new(move |_| load_history(slug(), None));
    let load_more = move |_| {
        if let Some(c) = history_cursor
            .get_untracked()
            .filter(|_| history_more.get_untracked())
        {
            load_history(untrack(slug), Some(c));
        }
    };
    let past = Memo::new(move |_| history.with(|h| group_past(h, day_key)));

    let refresh_secs = |p: &Option<PublicStatusPage>| {
        p.as_ref()
            .map(|p| p.config.auto_refresh_interval)
            .unwrap_or(300)
            .max(5) as i64
    };
    let interval = move || page.with(refresh_secs);
    let interval_untracked = move || page.with_untracked(refresh_secs);
    if let Ok(h) = set_interval_with_handle(
        move || {
            let next = elapsed.get_untracked() + 1;
            if next >= interval_untracked() {
                // Reset now so a slow fetch is not re-sent on every tick.
                elapsed.set(0);
                load();
            } else {
                elapsed.set(next);
            }
        },
        Duration::from_secs(1),
    ) {
        on_cleanup(move || h.clear());
    }
    on_cleanup(|| {
        set_document_theme("auto", None);
        crate::state::apply_theme();
    });
    on_cleanup(restore_head);

    let last_status = move |id: i64| {
        beats.with(|b| {
            b.heartbeat_list
                .get(&id.to_string())
                .and_then(|v| v.last().map(|h| h.status))
        })
    };
    let overall = move || {
        let ids: Vec<i64> = page.with(|p| {
            p.as_ref()
                .map(|p| {
                    p.config
                        .groups
                        .iter()
                        .flat_map(|g| g.monitors.iter().map(|m| m.monitor_id))
                        .collect()
                })
                .unwrap_or_default()
        });
        (
            ids.is_empty(),
            overall_status(ids.into_iter().filter_map(last_status)),
        )
    };
    let countdown = move || {
        let left = (interval() - elapsed.get()).max(0);
        format!("{:02}:{:02}", left / 60, left % 60)
    };
    let toggle = move |gid: &str| {
        let url = format!(
            "{}{}",
            pathname.get_untracked(),
            toggle_collapsed(&search.get_untracked(), gid)
        );
        navigate.with_value(|n| n(&url, Default::default()));
    };

    view! {
        <style>{STATUS_PAGE_CSS}</style>
        <div class="sp-container">
            {move || error.get().map(|e| view! { <div class="alert alert-danger mt-4">{e}</div> })}
            {move || page.get().map(|p| {
                let cfg = p.config.clone();
                let show_tags = cfg.show_tags;
                let show_cert = cfg.show_certificate_expiry;
                let last_only = cfg.show_only_last_heartbeat;
                let edit_href = format!("/status/{}/edit", cfg.slug);
                view! {
                    <header class="sp-header">
                        {cfg.icon.clone().filter(|i| !i.is_empty()).map(|src| view! { <img class="sp-logo" src=src alt="" width="70" height="70"/> })}
                        <h1 class="sp-title">{cfg.title.clone()}</h1>
                    </header>
                    <Show when=move || logged_in.get()>
                        <div class="sp-admin">
                            <a class="btn btn-primary" href=edit_href.clone()><Icon name="edit"/> " " {t("Edit Status Page")}</a>
                            <a class="btn btn-primary" href="/manage-status-page"><Icon name="dashboard"/> " " {t("Go to Dashboard")}</a>
                        </div>
                    </Show>
                    {p.incidents.iter().filter(|i| i.pin && !i.resolved).map(incident_banner).collect_view()}
                    {move || {
                        let (cls, icon, text) = match overall() {
                            (true, _) => ("sp-unknown", "?", t("No Services")),
                            (_, Some(Overall::AllUp)) => ("sp-ok", "✓", t("All Systems Operational")),
                            (_, Some(Overall::PartialDown)) => ("sp-warning", "!", t("Partially Degraded Service")),
                            (_, Some(Overall::AllDown)) => ("sp-danger", "✕", t("Degraded Service")),
                            (_, Some(Overall::Maintenance)) => ("sp-maint", "⚒", t("maintenanceStatus-under-maintenance")),
                            (_, None) => ("sp-unknown", "?", String::new()),
                        };
                        view! {
                            <div class=format!("sp-card sp-overall {cls}")>
                                <span class="sp-overall-icon" aria-hidden="true">{icon}</span>
                                <span>{text}</span>
                            </div>
                        }
                    }}
                    {p.maintenance.iter().map(maintenance_banner).collect_view()}
                    {cfg.description.clone().map(|d| view! { <div class="sp-description"><PlainText text=d/></div> })}
                    <div class="sp-groups">
                        {cfg.groups.is_empty().then(|| view! { <div class="sp-empty">{t("statusPageNothing")}</div> })}
                        {cfg.groups.iter().enumerate().map(|(gi, g)| {
                            let gid = if g.id != 0 { g.id.to_string() } else { format!("group{gi}") };
                            let gid2 = gid.clone();
                            let collapsed = Signal::derive(move || collapsed_ids(&search.get()).contains(&gid));
                            let monitors = g.monitors.clone();
                            view! {
                                <section class="sp-group">
                                    <h2 class="sp-group-title">
                                        <button type="button" class="sp-collapse" aria-expanded=move || (!collapsed.get()).to_string()
                                            on:click=move |_| toggle(&gid2)>
                                            <span class="sp-chevron" class:collapsed=collapsed><Icon name="chevron-down"/></span>
                                            {g.name.clone()}
                                        </button>
                                    </h2>
                                    {move || (!collapsed.get()).then(|| view! {
                                        <div class="sp-card sp-monitors">
                                            {monitors.is_empty().then(|| view! { <div class="sp-empty">{t("No Monitors")}</div> })}
                                            {monitors.iter().map(|m| monitor_row(m.clone(), beats, show_tags, show_cert, last_only)).collect_view()}
                                        </div>
                                    })}
                                </section>
                            }
                        }).collect_view()}
                    </div>
                    <Show when=move || past.with(|p| !p.is_empty())>
                        <section class="sp-past">
                            <h2 class="sp-past-title">{t("Past Incidents")}</h2>
                            {move || past.get().into_iter().map(|(day, list)| view! {
                                <div class="sp-past-day">
                                    <h4 class="sp-past-date">{day}</h4>
                                    <div class="sp-card sp-past-list">{list.iter().map(history_item).collect_view()}</div>
                                </div>
                            }).collect_view()}
                            <Show when=move || history_more.get()>
                                <div class="sp-load-more">
                                    <button type="button" class="btn btn-outline-secondary btn-sm"
                                        disabled=move || history_loading.get() on:click=load_more>
                                        {move || history_loading.get().then(|| view! { <span class="spinner-border spinner-border-sm me-1" role="status"></span> })}
                                        {t("Load More")}
                                    </button>
                                </div>
                            </Show>
                        </section>
                    </Show>
                    <footer class="sp-footer">
                        {cfg.footer_text.clone().map(|f| view! { <div class="sp-footer-text"><PlainText text=f/></div> })}
                        {cfg.show_powered_by.then(|| view! {
                            <p>{t("Powered by")} " ruptime"</p>
                        })}
                        {cfg.show_language_switcher.then(|| view! {
                            <div class="sp-language mb-2">
                                <select class="form-select form-select-sm" aria-label=move || t("Language")
                                    prop:value=crate::i18n::locale
                                    on:change=move |ev| crate::i18n::set_locale(&event_target_value(&ev))>
                                    {crate::i18n::LANGUAGES.iter().map(|(code, name)| view! {
                                        <option value=*code>{*name}</option>
                                    }).collect::<Vec<_>>()}
                                </select>
                            </div>
                        })}
                        <div class="sp-refresh">
                            <div>{move || t("lastUpdatedAt").replace("{date}", &fmt_datetime(&last_update.get()))}</div>
                            <div>{move || tf("statusPageRefreshIn", &[&countdown()])}</div>
                        </div>
                    </footer>
                    {cfg.custom_css.clone().filter(|c| !c.is_empty()).map(|css| view! { <style>{css}</style> })}
                }
            })}
        </div>
    }
}

/// Status page look (upstream StatusPage.vue / PublicGroupList.vue), on style.css's colour variables.
const STATUS_PAGE_CSS: &str = r#"
.sp-container { max-width: 1000px; margin: 0 auto; padding: 0 16px 24px; }
.sp-header { display: flex; align-items: center; gap: 16px; margin: 40px 0 28px; }
.sp-logo { width: 70px; height: 70px; object-fit: contain; }
.sp-title { margin: 0; font-size: 30px; font-weight: 700; }
.sp-card { background: var(--box); border-radius: var(--radius); box-shadow: var(--shadow); padding: 20px 24px; margin-bottom: 24px; }
.sp-overall { display: flex; align-items: center; gap: 12px; font-size: 20px; font-weight: 700; }
.sp-overall-icon { display: inline-flex; align-items: center; justify-content: center; width: 32px; height: 32px; border-radius: 50%; color: #fff; font-size: 18px; background: var(--secondary); }
.sp-ok .sp-overall-icon { background: var(--primary); color: var(--primary-text); }
.sp-warning .sp-overall-icon { background: var(--warning); }
.sp-danger .sp-overall-icon { background: var(--danger); }
.sp-maint .sp-overall-icon { background: var(--maintenance); }
.sp-incident { color: #fff; }
.sp-incident a { color: inherit; text-decoration: underline; }
.sp-incident-primary { background: var(--primary); color: var(--primary-text); }
.sp-incident-info { background: #0dcaf0; color: #052c33; }
.sp-incident-warning { background: var(--warning); color: #2b1d00; }
.sp-incident-danger { background: var(--danger); }
.sp-incident-light { background: #f8f9fa; color: #212529; }
.sp-incident-dark { background: #212529; }
.sp-incident-maintenance { background: var(--maintenance); }
.sp-incident-title { margin: 4px 0 8px; font-size: 20px; }
.sp-small { font-size: 13px; opacity: 0.8; margin-top: 12px; }
.sp-description { margin: 0 4px 24px; }
.sp-group { margin-bottom: 36px; }
.sp-admin { display: flex; flex-wrap: wrap; gap: 8px; margin-bottom: 24px; }
.sp-group-title { font-size: 22px; margin: 0 0 12px 4px; }
.sp-collapse { display: inline-flex; align-items: center; gap: 8px; padding: 0; border: 0; background: none; color: inherit; font: inherit; cursor: pointer; }
.sp-chevron { display: inline-flex; transition: transform 0.2s; }
.sp-chevron.collapsed { transform: rotate(-90deg); }
.sp-monitors { padding: 8px 12px; }
.sp-row { display: flex; align-items: center; gap: 16px; padding: 10px 8px; border-radius: var(--radius); }
.sp-row + .sp-row { border-top: 1px solid var(--border); border-radius: 0; }
.sp-row-info { flex: 1 1 55%; min-width: 0; display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
.sp-name { font-weight: 500; overflow-wrap: anywhere; }
.sp-row-bar { flex: 1 1 45%; min-width: 0; display: flex; justify-content: flex-end; overflow: hidden; }
.sp-empty { text-align: center; padding: 16px; color: var(--muted); }
.sp-footer { margin: 48px 0 24px; text-align: center; color: var(--muted); font-size: 14px; }
.sp-footer-text { margin-bottom: 12px; color: var(--text); }
.sp-language select { display: inline-block; width: auto; }
.sp-refresh { margin-top: 8px; }
.sp-past { margin-bottom: 24px; }
.sp-past-title { font-size: 26px; margin: 0 0 16px 4px; }
.sp-past-date { font-size: 18px; margin: 0 0 8px 4px; }
.sp-past-list { padding: 10px; }
.sp-history-item { display: flex; padding: 13px 15px 10px; border-radius: var(--radius); }
.sp-history-item:hover { background: var(--hover, rgba(127, 127, 127, 0.08)); }
.sp-history-item.resolved { opacity: 0.7; }
.sp-history-bar { width: 6px; border-radius: 3px; flex-shrink: 0; margin-right: 12px; }
.sp-history-body { flex: 1; min-width: 0; }
.sp-history-title { margin: 0; font-size: 18px; }
.sp-history-meta { font-size: 12px; color: var(--muted); margin-top: 8px; }
.sp-load-more { display: flex; justify-content: center; margin-top: 12px; }
@media (max-width: 600px) {
  .sp-header { margin-top: 24px; }
  .sp-title { font-size: 24px; }
  .sp-row { flex-direction: column; align-items: stretch; gap: 6px; }
  .sp-row-bar { justify-content: flex-start; }
}
"#;

fn incident_banner(i: &Incident) -> impl IntoView + use<> {
    let class = format!(
        "sp-card sp-incident sp-incident-{}",
        if i.style.is_empty() {
            "primary"
        } else {
            &i.style
        }
    );
    view! {
        <div class=class role="alert">
            <strong>{t("Incident")}</strong>
            <h4 class="sp-incident-title">{i.title.clone()}</h4>
            <div class="content"><PlainText text=i.content.clone()/></div>
            <div class="sp-small">
                {i.created_date.map(|d| format!("{}: {}", t("Date Created"), fmt_datetime(&d)))}
                <br/>
                {i.last_updated_date.map(|d| t("lastUpdatedAt").replace("{date}", &fmt_datetime(&d)))}
            </div>
        </div>
    }
}

/// One entry of the past incidents list (upstream components/IncidentHistory.vue, view mode).
fn history_item(i: &Incident) -> impl IntoView + use<> {
    let style = if i.style.is_empty() {
        "primary"
    } else {
        &i.style
    };
    view! {
        <div class="sp-history-item" class:resolved=i.resolved>
            <div class=format!("sp-history-bar sp-incident-{style}")></div>
            <div class="sp-history-body">
                <h5 class="sp-history-title">{i.title.clone()}</h5>
                <div class="content"><PlainText text=i.content.clone()/></div>
                <div class="sp-history-meta">
                    {i.created_date.map(|d| view! { <div>{t("createdAt").replace("{date}", &fmt_datetime(&d))}</div> })}
                    {i.last_updated_date.map(|d| view! { <div>{t("lastUpdatedAt").replace("{date}", &fmt_datetime(&d))}</div> })}
                </div>
            </div>
        </div>
    }
}

fn maintenance_banner(m: &Maintenance) -> impl IntoView + use<> {
    view! {
        <div class="sp-card sp-incident sp-incident-maintenance" role="alert">
            <h4 class="sp-incident-title">{m.title.clone()}</h4>
            <div class="content"><PlainText text=m.description.clone()/></div>
            {match (m.start_date, m.end_date) {
                (Some(s), Some(e)) => Some(format!("{} - {}", fmt_datetime(&s), fmt_datetime(&e))),
                (Some(s), None) => Some(fmt_datetime(&s)),
                _ => None,
            }.map(|s| view! { <div class="sp-small">{s}</div> })}
        </div>
    }
}

fn monitor_row(
    m: StatusPageMonitor,
    beats: RwSignal<StatusPageHeartbeats>,
    show_tags: bool,
    show_cert: bool,
    last_only: bool,
) -> impl IntoView {
    let key = m.monitor_id.to_string();
    let k2 = key.clone();
    let list = Signal::derive(move || {
        beats.with(|b| b.heartbeat_list.get(&key).cloned().unwrap_or_default())
    });
    let uptime =
        Signal::derive(move || beats.with(|b| b.uptime_list.get(&format!("{k2}_24")).copied()));
    let status = Signal::derive(move || list.with(|l| l.last().map(|h| h.status)));
    // The server sends `url` only for monitors whose link is to be shown (custom URL already applied).
    let name = match m.url.clone().filter(|u| !u.is_empty() && u != "https://") {
        Some(url) => {
            view! { <a href=url target="_blank" rel="noopener noreferrer">{m.name.clone()}</a> }
                .into_any()
        }
        None => view! { <span>{m.name.clone()}</span> }.into_any(),
    };
    view! {
        <div class="sp-row">
                <div class="sp-row-info">
                        {if last_only {
                            view! { <StatusBadge status/> }.into_any()
                        } else {
                            view! { <Uptime value=uptime status/> }.into_any()
                        }}
                        <span class="sp-name">{name}</span>
                        {show_tags.then(|| m.tags.iter().map(|tg| view! {
                            <TagBadge name=tg.name.clone() color=tg.color.clone() value=tg.value.clone()/>
                        }).collect_view())}
                        {m.cert_expiry_days.filter(|_| show_cert).map(|d| {
                            let msg = match m.cert_valid {
                                Some(false) => t("noOrBadCertificate"),
                                Some(true) => tn("days", d),
                                None => t("unknownDays"),
                            };
                            view! { <span class="badge bg-secondary ms-2">{format!("{}: {msg}", t("Cert Exp."))}</span> }
                        })}
                </div>
                <div class="sp-row-bar">
                    <HeartbeatBar beats=list small=true/>
                </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accent_text_is_readable() {
        assert_eq!(on_accent("#5cdd8b"), "#0b2e17");
        assert_eq!(on_accent("#1a2b3c"), "#ffffff");
        assert_eq!(on_accent("#00ff00"), "#0b2e17");
        assert_eq!(on_accent("#000000"), "#ffffff");
    }

    fn cfg(ty: &str, id: &str, url: Option<&str>) -> Config {
        Config {
            analytics_type: Some(ty.into()),
            analytics_id: Some(id.into()),
            analytics_script_url: url.map(String::from),
            ..Default::default()
        }
    }

    #[test]
    fn analytics_snippets() {
        let g = analytics_scripts(&cfg("google", " G-1 ", None));
        assert_eq!(
            g[0].src.as_deref(),
            Some("https://www.googletagmanager.com/gtag/js?id=G-1")
        );
        assert!(
            g[1].body
                .as_deref()
                .is_some_and(|b| b.ends_with("gtag('config', \"G-1\");"))
        );
        // The id cannot leave its string literal.
        let g = analytics_scripts(&cfg("google", "');alert(1)//\"</script>", None));
        assert!(
            g[1].body
                .as_deref()
                .is_some_and(|b| b.contains(r#"gtag('config', "');alert(1)//\"</script>");"#))
        );

        let u = analytics_scripts(&cfg("umami", "abc", Some("https://u.example/script.js")));
        assert_eq!(u.len(), 1);
        assert_eq!(u[0].src.as_deref(), Some("https://u.example/script.js"));
        assert!(u[0].attrs.contains(&("data-website-id", "abc".into())));
        let p = analytics_scripts(&cfg(
            "plausible",
            "example.com",
            Some("https://p.example/js/script.js"),
        ));
        assert!(p[0].attrs.contains(&("data-domain", "example.com".into())));
        let r = analytics_scripts(&cfg("rybbit", "7", Some("https://r.example/api/script.js")));
        assert!(r[0].attrs.contains(&("data-site-id", "7".into())));
        let m = analytics_scripts(&cfg("matomo", "3", Some("matomo.example")));
        assert!(m[0].body.as_deref().is_some_and(|b| {
            b.contains(r#"['setTrackerUrl', "//matomo.example/matomo.php"]"#)
                && b.contains(r#"['setSiteId', "3"]"#)
        }));
        assert_eq!(m[1].src.as_deref(), Some("//matomo.example/matomo.js"));

        // Incomplete or unknown configurations inject nothing.
        assert!(analytics_scripts(&cfg("umami", "abc", None)).is_empty());
        assert!(analytics_scripts(&cfg("google", " ", None)).is_empty());
        assert!(analytics_scripts(&cfg("other", "x", Some("y"))).is_empty());
        assert!(analytics_scripts(&Config::default()).is_empty());
    }

    #[test]
    fn past_incidents_grouping() {
        let inc = |id, day: &str, pin, resolved| Incident {
            id,
            title: day.into(),
            pin,
            resolved,
            ..Default::default()
        };
        let list = [
            inc(1, "d2", true, false), // active and pinned: shown on top, not here
            inc(2, "d2", false, false),
            inc(3, "d1", true, true),
            inc(4, "d2", false, true),
        ];
        let g = group_past(&list, |i| i.title.clone());
        let ids: Vec<(String, Vec<i64>)> = g
            .into_iter()
            .map(|(k, v)| (k, v.iter().map(|i| i.id).collect()))
            .collect();
        assert_eq!(ids, [("d2".into(), vec![2, 4]), ("d1".into(), vec![3])]);
    }

    #[test]
    fn collapse_query() {
        assert_eq!(
            collapsed_ids("?a=1&collapse=3&collapse=group0"),
            ["3", "group0"]
        );
        assert!(collapsed_ids("").is_empty());
        assert_eq!(toggle_collapsed("", "3"), "?collapse=3");
        assert_eq!(toggle_collapsed("?collapse=3", "3"), "");
        assert_eq!(
            toggle_collapsed("?a=1&collapse=3", "4"),
            "?a=1&collapse=3&collapse=4"
        );
        assert_eq!(
            toggle_collapsed("?a=1&collapse=3&collapse=4", "3"),
            "?a=1&collapse=4"
        );
    }
}
