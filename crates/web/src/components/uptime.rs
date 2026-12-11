//! Uptime percentage pill (upstream Uptime.vue).
use leptos::prelude::*;
use ruptime_core::Status;

use super::status_badge::status_class;
use crate::i18n::t;

/// Format a 0..1 ratio like upstream: rounded to 2 decimals, "N/A" when unknown.
pub fn format_uptime(v: Option<f64>) -> String {
    match v {
        Some(v) => super::format::fmt_percent(v)
            .unwrap_or_else(|| format!("{}%", (v * 10000.0).round() / 100.0)),
        None => t("notAvailableShort"),
    }
}

/// `value`: 0..1 or None. `status`: last beat status (colours the pill; Maintenance shows text).
#[component]
pub fn Uptime(
    #[prop(into)] value: Signal<Option<f64>>,
    #[prop(into)] status: Signal<Option<Status>>,
    #[prop(optional, into)] title: Option<Signal<String>>,
) -> impl IntoView {
    view! {
        <span class=move || format!("badge rounded-pill uptime bg-{}", status_class(status.get()))
            title=move || title.map(|t| t.get()).unwrap_or_default()>
            {move || if status.get() == Some(Status::Maintenance) { t("statusMaintenance") } else { format_uptime(value.get()) }}
        </span>
    }
}
