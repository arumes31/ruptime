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
                <Route path=path!("/") view=dashboard::Dashboard/>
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
