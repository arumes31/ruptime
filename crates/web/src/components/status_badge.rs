//! Status pill (upstream Status.vue) and colour helpers.
use leptos::prelude::*;
use ruptime_core::Status;

use crate::i18n::t;

/// CSS colour class suffix for a status: primary (up), danger, warning, maintenance, secondary (none).
pub fn status_class(s: Option<Status>) -> &'static str {
    match s {
        Some(Status::Up) => "primary",
        Some(Status::Down) => "danger",
        Some(Status::Pending) => "warning",
        Some(Status::Maintenance) => "maintenance",
        None => "secondary",
    }
}

pub fn status_text(s: Option<Status>) -> String {
    t(match s {
        Some(Status::Up) => "Up",
        Some(Status::Down) => "Down",
        Some(Status::Pending) => "Pending",
        Some(Status::Maintenance) => "statusMaintenance",
        None => "Unknown",
    })
}

/// `<StatusBadge status=Signal::derive(move || ...)/>`; `None` shows "Unknown".
#[component]
pub fn StatusBadge(#[prop(into)] status: Signal<Option<Status>>) -> impl IntoView {
    view! {
        <span class=move || format!("badge rounded-pill bg-{}", status_class(status.get()))>
            {move || status_text(status.get())}
        </span>
    }
}
