//! Settings > Backup: JSON export download and import with skip/overwrite. OWNER: web-admin agent.
use super::common::event_file;
use crate::api;
use crate::components::confirm::confirm;
use crate::components::toast::{toast_error, toast_result};
use crate::i18n::t;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;

#[component]
pub fn BackupSettings() -> impl IntoView {
    let mode = RwSignal::new("skip".to_string());
    let file = RwSignal::new_local(None::<web_sys::File>);
    let processing = RwSignal::new(false);
    let import = move |_| {
        let Some(f) = file.get_untracked() else {
            toast_error("Please choose a file to import.");
            return;
        };
        let mode = mode.get_untracked();
        spawn_local(async move {
            if !confirm("Are you sure want to import the backup?").await {
                return;
            }
            processing.set(true);
            let text = wasm_bindgen_futures::JsFuture::from(f.text())
                .await
                .ok()
                .and_then(|v| v.as_string());
            let res = match text.map(|t| serde_json::from_str::<Value>(&t)) {
                Some(Ok(data)) => {
                    let body = serde_json::json!({ "data": data, "mode": mode });
                    api::post::<_, ()>("/api/backup/import", &body).await
                }
                Some(Err(e)) => Err(format!("Invalid JSON: {e}")),
                None => Err("Cannot read file".into()),
            };
            processing.set(false);
            let _ = toast_result(res, "Backup successfully restored.");
        });
    };
    view! {
        <div class="my-4">
            <h4 class="mt-4 mb-2">{move || t("Export Backup")}</h4>
            <p>{move || t("You can backup all monitors and notifications into a JSON file.")}</p>
            // The session cookie rides along with a plain link.
            <a class="btn btn-primary" href="/api/backup/export" download="ruptime-backup.json">{move || t("Export")}</a>

            <h4 class="mt-5 mb-2">{move || t("Import Backup")}</h4>
            <div class="mb-3">
                <label class="form-label">{move || t("Options:")}</label>
                <div class="form-check">
                    <input id="import-skip" class="form-check-input" type="radio" name="importHandle"
                        prop:checked=move || mode.get() == "skip" on:change=move |_| mode.set("skip".into())/>
                    <label class="form-check-label" for="import-skip">{move || t("Skip existing")}</label>
                </div>
                <div class="form-check">
                    <input id="import-overwrite" class="form-check-input" type="radio" name="importHandle"
                        prop:checked=move || mode.get() == "overwrite" on:change=move |_| mode.set("overwrite".into())/>
                    <label class="form-check-label" for="import-overwrite">{move || t("Overwrite")}</label>
                </div>
            </div>
            <div class="mb-3">
                <input type="file" class="form-control" accept="application/json"
                    on:change=move |ev| file.set(event_file(&ev))/>
            </div>
            <button type="button" class="btn btn-outline-primary" disabled=move || processing.get() on:click=import>{move || t("Import")}</button>
        </div>
    }
}
