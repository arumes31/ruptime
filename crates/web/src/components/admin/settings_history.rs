//! Settings > Monitor History (upstream components/settings/MonitorHistory.vue). OWNER: web-admin agent.
use super::common::settings_ctx;
use crate::api;
use crate::components::confirm::confirm;
use crate::components::toast::{toast_error, toast_result};
use crate::i18n::t;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;

/// Bytes as human-readable text ("1.2 MB").
pub fn human_size(bytes: f64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes;
    let mut i = 0;
    while v >= 1000.0 && i < units.len() - 1 {
        v /= 1000.0;
        i += 1;
    }
    if i == 0 {
        format!("{v} B")
    } else {
        format!("{v:.1} {}", units[i])
    }
}

#[component]
pub fn MonitorHistorySettings() -> impl IntoView {
    let ctx = settings_ctx();
    let size = RwSignal::new(None::<f64>);
    let load_size = move || {
        spawn_local(async move {
            match api::get::<Value>("/api/database/size").await {
                Ok(v) => size.set(v.get("bytes").and_then(Value::as_f64)),
                Err(e) => toast_error(e),
            }
        })
    };
    load_size();
    let clear = move |_| {
        spawn_local(async move {
            if !confirm("Are you sure want to delete ALL statistics?").await {
                return;
            }
            let res = api::delete("/api/statistics").await;
            let _ = toast_result(res, "Cleared.");
            load_size();
        });
    };
    let shrink = move |_| {
        spawn_local(async move {
            let res = api::post::<_, ()>("/api/database/shrink", &()).await;
            let _ = toast_result(res, "Done.");
            load_size();
        })
    };
    view! {
        <div class="my-4">
            <label for="keepDataPeriodDays" class="form-label">
                {move || format!("Keep monitor history data for {} days.", ctx.get("keepDataPeriodDays"))}
            </label>
            <input id="keepDataPeriodDays" type="number" class="form-control" required min="0" step="1"
                prop:value=move || ctx.get("keepDataPeriodDays").to_string()
                on:input=move |ev| ctx.set("keepDataPeriodDays", event_target_value(&ev).parse::<i64>().unwrap_or(0))/>
            <div class="form-text">{move || t("Set to 0 for infinite retention.")}</div>
            <div class="my-2">
                <button class="btn btn-primary" type="button" on:click=move |_| ctx.save(None, |_| ())>{move || t("Save")}</button>
            </div>
            <div class="my-4">
                <div class="my-3">"Database Size: " {move || size.get().map(human_size).unwrap_or_default()}</div>
                <button class="btn btn-primary" type="button" on:click=shrink>{move || t("Shrink Database")}</button>
            </div>
            <button id="clearAllStats-btn" class="btn btn-outline-danger me-2 mb-2" type="button" on:click=clear>
                {move || t("Clear all statistics")}
            </button>
        </div>
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sizes() {
        assert_eq!(super::human_size(512.0), "512 B");
        assert_eq!(super::human_size(1_234_567.0), "1.2 MB");
    }
}
