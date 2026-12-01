//! Router. OWNER: orchestrator (route table frozen; layout may be filled by web-core).
use leptos::prelude::*;
use leptos_router::components::{Route, Router, Routes};
use leptos_router::path;

use crate::pages::*;

#[component]
pub fn App() -> impl IntoView {
    view! {
        <Router>
            <Routes fallback=|| "Page not found.">
                <Route path=path!("/setup") view=setup::Setup/>
                <Route path=path!("/login") view=login::Login/>
                <Route path=path!("/") view=Entry/>
                <Route path=path!("/dashboard") view=dashboard::Dashboard/>
                <Route path=path!("/dashboard/:id") view=monitor_detail::MonitorDetail/>
                <Route path=path!("/add") view=monitor_edit::MonitorEdit/>
                <Route path=path!("/edit/:id") view=monitor_edit::MonitorEdit/>
                <Route path=path!("/clone/:id") view=monitor_edit::MonitorEdit/>
                <Route path=path!("/settings") view=settings::Settings/>
                <Route path=path!("/settings/:page") view=settings::Settings/>
                <Route path=path!("/manage-status-page") view=manage_status_pages::ManageStatusPages/>
                <Route path=path!("/add-status-page") view=manage_status_pages::ManageStatusPages/>
                <Route path=path!("/status/:slug") view=status_page::StatusPage/>
                <Route path=path!("/status/:slug/edit") view=status_page_edit::StatusPageEdit/>
                <Route path=path!("/maintenance") view=maintenance::Maintenance/>
                <Route path=path!("/add-maintenance") view=maintenance_edit::MaintenanceEdit/>
                <Route path=path!("/maintenance/:id/edit") view=maintenance_edit::MaintenanceEdit/>
            </Routes>
        </Router>
    }
}

/// `/`: a status page mapped to this domain or set as entry page (upstream /api/entry-page), else the dashboard.
#[component]
fn Entry() -> impl IntoView {
    let navigate = leptos_router::hooks::use_navigate();
    let target = LocalResource::new(|| async {
        let v: serde_json::Value = crate::api::get("/api/entry-page").await.unwrap_or_default();
        let slug = match v["type"].as_str() {
            Some("statusPageMatchedDomain") => v["statusPageSlug"].as_str().map(str::to_owned),
            _ => v["entryPage"]
                .as_str()
                .and_then(|e| e.strip_prefix("statusPage-"))
                .map(str::to_owned),
        };
        slug.map(|s| format!("/status/{s}"))
    });
    Effect::new(move || {
        if let Some(Some(path)) = target.get() {
            navigate(&path, Default::default());
        }
    });
    move || match target.get() {
        Some(None) => view! { <dashboard::Dashboard/> }.into_any(),
        _ => ().into_any(),
    }
}
