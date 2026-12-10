//! Maintenance list (upstream pages/ManageMaintenance.vue). OWNER: web-admin agent.
use crate::api;
use crate::components::admin::common::maintenance_status_badge;
use crate::components::confirm::confirm;
use crate::components::layout::Layout;
use crate::components::toast::{toast_error, toast_result};
use crate::i18n::t;
use crate::state::app;
use chrono::{DateTime, Duration, Utc};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use ruptime_core::Maintenance as Item;

/// "+01:00" / "-05:30" -> minutes east of UTC.
fn offset_minutes(s: &str) -> Option<i64> {
    let (sign, rest) = match s.split_at_checked(1)? {
        ("+", r) => (1, r),
        ("-", r) => (-1, r),
        _ => return None,
    };
    let (h, m) = rest.split_once(':')?;
    Some(sign * (h.parse::<i64>().ok()? * 60 + m.parse::<i64>().ok()?))
}

/// Wall-clock text of an instant at a fixed UTC offset (upstream MaintenanceTime.vue format).
fn slot_text(t: DateTime<Utc>, offset: Option<&str>) -> String {
    let min = offset.and_then(offset_minutes).unwrap_or(0);
    (t + Duration::minutes(min))
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

/// Current/next window of a maintenance: (window, zone) pills.
fn window_pills(m: &Item) -> Vec<String> {
    if m.strategy == "manual" {
        return vec![t("Manual")];
    }
    let Some(slot) = m.timeslots.first() else {
        return vec![];
    };
    let off = m.timezone_offset.as_deref();
    let text = |d: Option<DateTime<Utc>>| d.map(|d| slot_text(d, off)).unwrap_or_default();
    let zone = m
        .timezone
        .as_deref()
        .filter(|z| !matches!(*z, "UTC" | "SAME_AS_SERVER" | ""))
        .unwrap_or_default();
    vec![
        format!("{} - {}", text(slot.start_date), text(slot.end_date)),
        format!("UTC{} {zone}", off.unwrap_or("+00:00"))
            .trim()
            .to_string(),
    ]
}

#[component]
pub fn Maintenance() -> impl IntoView {
    view! { <Layout><List/></Layout> }
}

#[component]
fn List() -> impl IntoView {
    let items = RwSignal::new(None::<Vec<Item>>);
    let load = move || {
        spawn_local(async move {
            match api::get::<Vec<Item>>("/api/maintenance").await {
                Ok(v) => items.set(Some(v)),
                Err(e) => toast_error(e),
            }
        })
    };
    // Refetch on live MaintenanceChanged events.
    Effect::new(move |_| {
        app().maintenance_rev.track();
        load();
    });
    let act = move |id: i64, what: &'static str| {
        spawn_local(async move {
            let res = match what {
                "delete" => {
                    if !confirm(t("deleteMaintenanceMsg")).await {
                        return;
                    }
                    api::delete(&format!("/api/maintenance/{id}")).await
                }
                "pause" => {
                    if !confirm(t("pauseMaintenanceMsg")).await {
                        return;
                    }
                    api::post::<_, ()>(&format!("/api/maintenance/{id}/pause"), &()).await
                }
                _ => api::post::<_, ()>(&format!("/api/maintenance/{id}/resume"), &()).await,
            };
            let msg = match what {
                "delete" => t("successDeleted"),
                "pause" => t("successPaused"),
                _ => t("successResumed"),
            };
            let _ = toast_result(res, &msg);
            load();
        })
    };
    view! {
        <div>
            <h1 class="mb-3">{move || t("Maintenance")}</h1>
            <div>
                <A href="/add-maintenance" attr:class="btn btn-primary mb-3">"+ " {move || t("Schedule Maintenance")}</A>
            </div>
            <div class="shadow-box mt-list">
                {move || match items.get() {
                    None => view! { <p class="p-3">"…"</p> }.into_any(),
                    Some(v) if v.is_empty() => view! { <div class="text-center p-3">{t("No Maintenance")}</div> }.into_any(),
                    Some(v) => view! {
                        <div class="mt-head" aria-hidden="true">
                            <span>{t("Status")}</span><span>{t("Title")}</span><span>{t("Window")}</span>
                        </div>
                        {v.into_iter().map(|m| {
                        let cls = maintenance_status_badge(&m.status);
                        let id = m.id;
                        let pills = window_pills(&m);
                        view! {
                            <div class="mt-row">
                                <span><span class=format!("badge rounded-pill {cls}")>{t(&format!("maintenanceStatus-{}", if m.status.is_empty() { "unknown" } else { &m.status }))}</span></span>
                                <strong class="mt-title">{m.title.clone()}</strong>
                                <div class="mt-window">{pills.into_iter().map(|p| view! { <span>{p}</span> }).collect_view()}</div>
                                <div class="mt-actions">
                                    {if m.active {
                                        view! { <button type="button" class="btn btn-sm btn-normal" on:click=move |_| act(id, "pause")>{t("Pause")}</button> }.into_any()
                                    } else {
                                        view! { <button type="button" class="btn btn-sm btn-primary" on:click=move |_| act(id, "resume")>{t("Resume")}</button> }.into_any()
                                    }}
                                    <A href=format!("/maintenance/clone/{id}") attr:class="btn btn-sm btn-normal">{t("Clone")}</A>
                                    <A href=format!("/maintenance/{id}/edit") attr:class="btn btn-sm btn-normal">{t("Edit")}</A>
                                    <button type="button" class="btn btn-sm btn-danger" on:click=move |_| act(id, "delete")>{t("Delete")}</button>
                                </div>
                            </div>
                        }
                    }).collect_view()}
                    }.into_any(),
                }}
            </div>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slots_at_offset() {
        assert_eq!(offset_minutes("+01:00"), Some(60));
        assert_eq!(offset_minutes("-05:30"), Some(-330));
        assert_eq!(offset_minutes("bogus"), None);
        let t = DateTime::parse_from_rfc3339("2026-12-05T23:30:00Z")
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_default();
        assert_eq!(slot_text(t, Some("+01:00")), "2026-12-06 00:30");
        assert_eq!(slot_text(t, None), "2026-12-05 23:30");
    }
}
