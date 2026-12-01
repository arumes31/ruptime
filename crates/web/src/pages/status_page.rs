//! Public status page /status/:slug, no login needed (upstream pages/StatusPage.vue, view mode).
//! OWNER: web-admin agent.
use std::time::Duration;

use crate::api;
use crate::components::admin::common::{Overall, PlainText, overall_status};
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
    if let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element())
    {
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
            let (page_url, beats_url) = (
                format!("/api/status-page/{slug}"),
                format!("/api/status-page/heartbeat/{slug}"),
            );
            let (p, hb) = futures::join!(
                api::get::<PublicStatusPage>(&page_url),
                api::get::<StatusPageHeartbeats>(&beats_url)
            );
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
    on_cleanup(crate::state::apply_theme);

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

    view! {
        <style>{STATUS_PAGE_CSS}</style>
        <div class="sp-container">
            {move || error.get().map(|e| view! { <div class="alert alert-danger mt-4">{e}</div> })}
            {move || page.get().map(|p| {
                let cfg = p.config.clone();
                let show_tags = cfg.show_tags;
                let show_cert = cfg.show_certificate_expiry;
                view! {
                    <header class="sp-header">
                        {cfg.icon.clone().filter(|i| !i.is_empty()).map(|src| view! { <img class="sp-logo" src=src alt="" width="70" height="70"/> })}
                        <h1 class="sp-title">{cfg.title.clone()}</h1>
                    </header>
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
                        {cfg.groups.iter().map(|g| view! {
                            <section class="sp-group">
                                <h2 class="sp-group-title">{g.name.clone()}</h2>
                                <div class="sp-card sp-monitors">
                                    {g.monitors.is_empty().then(|| view! { <div class="sp-empty">{t("No Monitors")}</div> })}
                                    {g.monitors.iter().map(|m| monitor_row(m.clone(), beats, show_tags, show_cert)).collect_view()}
                                </div>
                            </section>
                        }).collect_view()}
                    </div>
                    <footer class="sp-footer">
                        {cfg.footer_text.clone().map(|f| view! { <div class="sp-footer-text"><PlainText text=f/></div> })}
                        {cfg.show_powered_by.then(|| view! {
                            <p>{t("Powered by")} " "
                                <a target="_blank" rel="noopener noreferrer" href="https://github.com/louislam/uptime-kuma">{t("Uptime Kuma")}</a>
                            </p>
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
.sp-group-title { font-size: 22px; margin: 0 0 12px 4px; }
.sp-monitors { padding: 8px 12px; }
.sp-row { display: flex; align-items: center; gap: 16px; padding: 10px 8px; border-radius: var(--radius); }
.sp-row + .sp-row { border-top: 1px solid var(--border); border-radius: 0; }
.sp-row-info { flex: 1 1 55%; min-width: 0; display: flex; align-items: center; flex-wrap: wrap; gap: 8px; }
.sp-name { font-weight: 500; overflow-wrap: anywhere; }
.sp-row-bar { flex: 1 1 45%; min-width: 0; display: flex; justify-content: flex-end; overflow: hidden; }
.sp-empty { text-align: center; padding: 16px; color: var(--muted); }
.sp-footer { margin: 48px 0 24px; text-align: center; color: var(--muted); font-size: 14px; }
.sp-footer-text { margin-bottom: 12px; color: var(--text); }
.sp-refresh { margin-top: 8px; }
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
) -> impl IntoView {
    let key = m.monitor_id.to_string();
    let k2 = key.clone();
    let list = Signal::derive(move || {
        beats.with(|b| b.heartbeat_list.get(&key).cloned().unwrap_or_default())
    });
    let uptime =
        Signal::derive(move || beats.with(|b| b.uptime_list.get(&format!("{k2}_24")).copied()));
    let status = Signal::derive(move || list.with(|l| l.last().map(|h| h.status)));
    let name = match m.url.clone().filter(|u| m.send_url && !u.is_empty()) {
        Some(url) => {
            view! { <a href=url target="_blank" rel="noopener noreferrer">{m.name.clone()}</a> }
                .into_any()
        }
        None => view! { <span>{m.name.clone()}</span> }.into_any(),
    };
    view! {
        <div class="sp-row">
                <div class="sp-row-info">
                        <Uptime value=uptime status/>
                        <span class="sp-name">{name}</span>
                        {show_tags.then(|| m.tags.iter().map(|tg| view! {
                            <TagBadge name=tg.name.clone() color=tg.color.clone() value=tg.value.clone()/>
                        }).collect_view())}
                        {m.cert_expiry_days.filter(|_| show_cert).map(|d| view! {
                            <span class="badge bg-secondary ms-2">{format!("{}: {}", t("Cert Exp."), tn("days", d))}</span>
                        })}
                </div>
                <div class="sp-row-bar">
                    <HeartbeatBar beats=list small=true/>
                </div>
        </div>
    }
}
