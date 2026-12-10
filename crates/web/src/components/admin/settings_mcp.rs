//! Settings > MCP: the MCP server for AI assistants, switched separately from the REST API.
use super::common::settings_ctx;
use crate::i18n::{t, tf};
use leptos::prelude::*;

#[component]
pub fn McpSettings() -> impl IntoView {
    let ctx = settings_ctx();
    let endpoint = web_sys::window()
        .and_then(|w| w.location().origin().ok())
        .unwrap_or_default()
        + "/mcp";
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        ctx.save(None, |_| ());
    };
    view! {
        <form class="my-4" autocomplete="off" on:submit=submit>
            <div class="mb-4">
                <div class="form-check form-switch">
                    <input id="mcpEnabled" class="form-check-input" type="checkbox"
                        prop:checked=move || ctx.bool("mcpEnabled") on:change=move |ev| ctx.set("mcpEnabled", event_target_checked(&ev))/>
                    <label class="form-check-label" for="mcpEnabled">{move || t("mcpEnabled")}</label>
                </div>
                <div class="form-text">{move || tf("mcpDescription", &[&endpoint])}</div>
                <Show when=move || ctx.bool("mcpEnabled")>
                    <div class="form-check form-switch mt-3">
                        <input id="mcpWriteEnabled" class="form-check-input" type="checkbox"
                            prop:checked=move || ctx.bool("mcpWriteEnabled") on:change=move |ev| ctx.set("mcpWriteEnabled", event_target_checked(&ev))/>
                        <label class="form-check-label" for="mcpWriteEnabled">{move || t("mcpWriteEnabled")}</label>
                    </div>
                    <div class="form-text">{move || t("mcpWriteDescription")}</div>
                </Show>
            </div>
            <div>
                <button class="btn btn-primary" type="submit">{move || t("Save")}</button>
            </div>
        </form>
    }
}
