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
    // Export and import both ask for the password again (backups hold every stored secret).
    let password = RwSignal::new(String::new());
    let export = move |_| {
        let body = serde_json::json!({ "password": password.get_untracked() });
        spawn_local(async move {
            processing.set(true);
            let res = api::post::<_, Value>("/api/backup/export", &body)
                .await
                .and_then(|data| download_json("ruptime-backup.json", &data));
            processing.set(false);
            if let Err(e) = res {
                toast_error(e);
            }
        });
    };
    let import = move |_| {
        let Some(f) = file.get_untracked() else {
            toast_error(t("Please choose a file to import."));
            return;
        };
        let mode = mode.get_untracked();
        spawn_local(async move {
            if !confirm(t("confirmImportMsg")).await {
                return;
            }
            processing.set(true);
            let text = wasm_bindgen_futures::JsFuture::from(f.text())
                .await
                .ok()
                .and_then(|v| v.as_string());
            let res = match text.map(|t| serde_json::from_str::<Value>(&t)) {
                Some(Ok(data)) => {
                    let body = serde_json::json!({ "data": data, "mode": mode, "password": password.get_untracked() });
                    api::post::<_, ()>("/api/backup/import", &body).await
                }
                Some(Err(e)) => Err(format!("{}: {e}", t("Invalid JSON"))),
                None => Err(t("Cannot read file")),
            };
            processing.set(false);
            let _ = toast_result(res, &t("successBackupRestored"));
        });
    };
    view! {
        <div class="my-4">
            <h4 class="mt-4 mb-2">{move || t("Export Backup")}</h4>
            <p>{move || t("backupDescription")}</p>
            <div class="mb-3" style="max-width: 24rem">
                <label class="form-label" for="backup-password">{move || t("Current Password")}</label>
                <input id="backup-password" type="password" class="form-control" autocomplete="current-password"
                    prop:value=move || password.get() on:input=move |ev| password.set(event_target_value(&ev))/>
                <div class="form-text">{move || t("backupPasswordHint")}</div>
            </div>
            <button type="button" class="btn btn-primary" disabled=move || processing.get() on:click=export>{move || t("Export")}</button>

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

/// Saves `data` as a JSON file through a temporary object URL.
fn download_json(name: &str, data: &Value) -> Result<(), String> {
    use wasm_bindgen::JsCast;
    let text = serde_json::to_string_pretty(data).map_err(|e| e.to_string())?;
    let parts = js_sys::Array::of1(&text.into());
    let opts = web_sys::BlobPropertyBag::new();
    opts.set_type("application/json");
    let blob = web_sys::Blob::new_with_str_sequence_and_options(&parts, &opts)
        .map_err(|_| t("Cannot create file"))?;
    let url =
        web_sys::Url::create_object_url_with_blob(&blob).map_err(|_| t("Cannot create file"))?;
    let a = document()
        .create_element("a")
        .map_err(|_| t("Cannot create file"))?
        .unchecked_into::<web_sys::HtmlAnchorElement>();
    a.set_href(&url);
    a.set_download(name);
    a.click();
    let _ = web_sys::Url::revoke_object_url(&url);
    Ok(())
}
