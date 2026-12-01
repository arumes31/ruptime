//! Public status page /status/:slug, no login needed (upstream pages/StatusPage.vue, view mode).
//! OWNER: web-admin agent.
use std::time::Duration;

use crate::api;
use crate::components::admin::common::{overall_status, Overall, PlainText};
use crate::components::format::fmt_datetime;
use crate::components::heartbeat_bar::HeartbeatBar;
use crate::components::tags::TagBadge;
use crate::components::uptime::Uptime;
use crate::i18n::{t, tf, tn};
use kuma_core::{Incident, Maintenance, PublicStatusPage, StatusPageHeartbeats, StatusPageMonitor};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_params_map;

fn set_document_theme(theme: &str) {
    if let Some(el) = web_sys::window().and_then(|w| w.document()).and_then(|d| d.document_element()) {
        let _ = match theme {
            "light" | "dark" => el.set_attribute("data-theme", theme),
            _ => el.remove_attribute("data-theme"),
        };
    }
}

fn set_title(title: &str) {
    if let Some(d) = web_sys::window().and_then(|w| w.document()) {
        d.set_title(title);
    }
}

#[component]
pub fn StatusPage() -> impl IntoView {
    let params = use_params_map();
    let slug = move || params.with(|p| p.get("slug")).unwrap_or_default();
    let page = RwSignal::new(None::<PublicStatusPage>);
    let beats = RwSignal::new(StatusPageHeartbeats::default());
    let error = RwSignal::new(None::<String>);
    let elapsed = RwSignal::new(0i64);
    let last_update = RwSignal::new(chrono::Utc::now());

    let load = move || {
        let slug = slug();
        spawn_local(async move {
            let (page_url, beats_url) = (format!("/api/status-page/{slug}"), format!("/api/status-page/heartbeat/{slug}"));
            let (p, hb) = futures::join!(api::get::<PublicStatusPage>(&page_url), api::get::<StatusPageHeartbeats>(&beats_url));
            match p {
                Ok(p) => {
                    set_title(&p.config.title);
                    set_document_theme(&p.config.theme);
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

    let refresh_secs = |p: &Option<PublicStatusPage>| p.as_ref().map(|p| p.config.auto_refresh_interval).unwrap_or(300).max(5) as i64;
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
    on_cleanup(crate::state::apply_theme);

    let last_status = move |id: i64| beats.with(|b| b.heartbeat_list.get(&id.to_string()).and_then(|v| v.last().map(|h| h.status)));
    let overall = move || {
        let ids: Vec<i64> = page.with(|p| {
            p.as_ref().map(|p| p.config.groups.iter().flat_map(|g| g.monitors.iter().map(|m| m.monitor_id)).collect()).unwrap_or_default()
        });
        (ids.is_empty(), overall_status(ids.into_iter().filter_map(last_status)))
    };
    let countdown = move || {
        let left = (interval() - elapsed.get()).max(0);
        format!("{:02}:{:02}", left / 60, left % 60)
    };

    view! {
        <div class="container status-page">
            {move || error.get().map(|e| view! { <div class="alert alert-danger mt-4">{e}</div> })}
            {move || page.get().map(|p| {
                let cfg = p.config.clone();
                let show_tags = cfg.show_tags;
                let show_cert = cfg.show_certificate_expiry;
                view! {
                    <div class="my-4 d-flex align-items-center gap-3">
                        {cfg.icon.clone().filter(|i| !i.is_empty()).map(|src| view! { <img class="logo" src=src alt="" width="70" height="70"/> })}
                        <h1 class="title">{cfg.title.clone()}</h1>
                    </div>
                    {p.incidents.iter().filter(|i| i.pin && !i.resolved).map(incident_banner).collect_view()}
                    <div class="shadow-box list p-4 overall-status mb-4">
                        {move || match overall() {
                            (true, _) => view! { <div>{t("No Services")}</div> }.into_any(),
                            (_, Some(Overall::AllUp)) => view! { <div class="ok">"✔ " {t("All Systems Operational")}</div> }.into_any(),
                            (_, Some(Overall::PartialDown)) => view! { <div class="warning">"! " {t("Partially Degraded Service")}</div> }.into_any(),
                            (_, Some(Overall::AllDown)) => view! { <div class="danger">"✖ " {t("Degraded Service")}</div> }.into_any(),
                            (_, Some(Overall::Maintenance)) => view! { <div class="status-maintenance">{t("maintenanceStatus-under-maintenance")}</div> }.into_any(),
                            (_, None) => view! { <div>"?"</div> }.into_any(),
                        }}
                    </div>
                    {p.maintenance.iter().map(maintenance_banner).collect_view()}
                    {cfg.description.clone().map(|d| view! { <div class="description p-2 mb-4"><PlainText text=d/></div> })}
                    <div class="mb-4">
                        {cfg.groups.is_empty().then(|| view! { <div class="text-center">{t("statusPageNothing")}</div> })}
                        {cfg.groups.iter().map(|g| view! {
                            <div class="mb-5 group-list">
                                <h2 class="group-title">{g.name.clone()}</h2>
                                <div class="shadow-box monitor-list">
                                    {g.monitors.is_empty().then(|| view! { <div class="text-center p-3">{t("No Monitors")}</div> })}
                                    {g.monitors.iter().map(|m| monitor_row(m.clone(), beats, show_tags, show_cert)).collect_view()}
                                </div>
                            </div>
                        }).collect_view()}
                    </div>
                    <footer class="mt-5 mb-4">
                        {cfg.footer_text.clone().map(|f| view! { <div class="custom-footer-text p-2"><PlainText text=f/></div> })}
                        {cfg.show_powered_by.then(|| view! {
                            <p>{t("Powered by")} " "
                                <a target="_blank" rel="noopener noreferrer" href="https://github.com/louislam/uptime-kuma">{t("Uptime Kuma")}</a>
                            </p>
                        })}
                        <div class="refresh-info mb-2">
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

fn incident_banner(i: &Incident) -> impl IntoView + use<> {
    let class = format!("shadow-box alert mb-4 p-4 incident bg-{}", if i.style.is_empty() { "primary" } else { &i.style });
    view! {
        <div class=class role="alert">
            <strong>{t("Incident")}</strong>
            <h4 class="alert-heading">{i.title.clone()}</h4>
            <div class="content"><PlainText text=i.content.clone()/></div>
            <div class="date mt-3">
                {i.created_date.map(|d| format!("{}: {}", t("Date Created"), fmt_datetime(&d)))}
                <br/>
                {i.last_updated_date.map(|d| t("lastUpdatedAt").replace("{date}", &fmt_datetime(&d)))}
            </div>
        </div>
    }
}

fn maintenance_banner(m: &Maintenance) -> impl IntoView + use<> {
    view! {
        <div class="shadow-box alert mb-4 p-3 bg-maintenance mt-4" role="alert">
            <h4 class="alert-heading">{m.title.clone()}</h4>
            <div class="content"><PlainText text=m.description.clone()/></div>
            {match (m.start_date, m.end_date) {
                (Some(s), Some(e)) => Some(format!("{} - {}", fmt_datetime(&s), fmt_datetime(&e))),
                (Some(s), None) => Some(fmt_datetime(&s)),
                _ => None,
            }.map(|s| view! { <div class="timeslot">{s}</div> })}
        </div>
    }
}

fn monitor_row(m: StatusPageMonitor, beats: RwSignal<StatusPageHeartbeats>, show_tags: bool, show_cert: bool) -> impl IntoView {
    let key = m.monitor_id.to_string();
    let k2 = key.clone();
    let list = Signal::derive(move || beats.with(|b| b.heartbeat_list.get(&key).cloned().unwrap_or_default()));
    let uptime = Signal::derive(move || beats.with(|b| b.uptime_list.get(&format!("{k2}_24")).copied()));
    let status = Signal::derive(move || list.with(|l| l.last().map(|h| h.status)));
    let name = match m.url.clone().filter(|u| m.send_url && !u.is_empty()) {
        Some(url) => view! { <a href=url target="_blank" rel="noopener noreferrer">{m.name.clone()}</a> }.into_any(),
        None => view! { <span>{m.name.clone()}</span> }.into_any(),
    };
    view! {
        <div class="item">
            <div class="row">
                <div class="col-9 col-md-8 small-padding">
                    <div class="info">
                        <Uptime value=uptime status/>
                        " " {name}
                        {show_tags.then(|| m.tags.iter().map(|tg| view! {
                            <TagBadge name=tg.name.clone() color=tg.color.clone() value=tg.value.clone()/>
                        }).collect_view())}
                        {m.cert_expiry_days.filter(|_| show_cert).map(|d| view! {
                            <span class="badge bg-secondary ms-2">{format!("{}: {}", t("Cert Exp."), tn("days", d))}</span>
                        })}
                    </div>
                </div>
                <div class="col-3 col-md-4">
                    <HeartbeatBar beats=list small=true/>
                </div>
            </div>
        </div>
    }
}
