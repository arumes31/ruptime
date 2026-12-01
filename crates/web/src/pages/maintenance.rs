//! Maintenance list (upstream pages/ManageMaintenance.vue). OWNER: web-admin agent.
use crate::api;
use crate::components::admin::common::maintenance_status_badge;
use crate::components::confirm::confirm;
use crate::components::format::fmt_datetime;
use crate::components::layout::Layout;
use crate::components::toast::{toast_error, toast_result};
use crate::i18n::t;
use crate::state::app;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use ruptime_core::Maintenance as Item;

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
            <div class="shadow-box">
                {move || match items.get() {
                    None => view! { <p class="p-3">"…"</p> }.into_any(),
                    Some(v) if v.is_empty() => view! { <div class="text-center p-3">{t("No Maintenance")}</div> }.into_any(),
                    Some(v) => v.into_iter().map(|m| {
                        let cls = maintenance_status_badge(&m.status);
                        let id = m.id;
                        let window = match (m.start_date, m.end_date) {
                            (Some(s), Some(e)) => format!("{} - {}", fmt_datetime(&s), fmt_datetime(&e)),
                            (Some(s), None) => fmt_datetime(&s),
                            _ => String::new(),
                        };
                        view! {
                            <div class="item d-flex justify-content-between align-items-center flex-wrap gap-2 p-3">
                                <div class="info">
                                    <span class=format!("badge {cls} me-2")>{t(&format!("maintenanceStatus-{}", if m.status.is_empty() { "unknown" } else { &m.status }))}</span>
                                    <strong class="title">{m.title.clone()}</strong>
                                    <div class="small text-muted">{window}</div>
                                </div>
                                <div class="buttons d-flex gap-2">
                                    {if m.active {
                                        view! { <button type="button" class="btn btn-sm btn-normal" on:click=move |_| act(id, "pause")>{t("Pause")}</button> }.into_any()
                                    } else {
                                        view! { <button type="button" class="btn btn-sm btn-primary" on:click=move |_| act(id, "resume")>{t("Resume")}</button> }.into_any()
                                    }}
                                    <A href=format!("/maintenance/{id}/edit") attr:class="btn btn-sm btn-normal">{t("Edit")}</A>
                                    <button type="button" class="btn btn-sm btn-danger" on:click=move |_| act(id, "delete")>{t("Delete")}</button>
                                </div>
                            </div>
                        }
                    }).collect_view().into_any(),
                }}
            </div>
        </div>
    }
}
