//! Settings > General (upstream components/settings/General.vue). OWNER: web-admin agent.
use super::common::{options, guess_timezone, settings_ctx, timezone_list};
use crate::state::{local_get, local_set};
use crate::components::toast::{toast_error};
use crate::api;
use kuma_core::StatusPage;
use crate::i18n::t;
use leptos::prelude::*;
use leptos::task::spawn_local;

#[component]
fn RadioPair(
    name: &'static str,
    yes: &'static str,
    no: &'static str,
    value: Signal<bool>,
    on_set: impl Fn(bool) + Copy + 'static,
) -> impl IntoView {
    view! {
        <div class="form-check">
            <input id=format!("{name}-yes") class="form-check-input" type="radio" name=name
                prop:checked=move || value.get() on:change=move |_| on_set(true)/>
            <label class="form-check-label" for=format!("{name}-yes")>{move || t(yes)}</label>
        </div>
        <div class="form-check">
            <input id=format!("{name}-no") class="form-check-input" type="radio" name=name
                prop:checked=move || !value.get() on:change=move |_| on_set(false)/>
            <label class="form-check-label" for=format!("{name}-no")>{move || t(no)}</label>
        </div>
    }
}

#[component]
pub fn GeneralSettings() -> impl IntoView {
    let ctx = settings_ctx();
    let zones = StoredValue::new(timezone_list());
    let display_tz = RwSignal::new(local_get("timezone").unwrap_or_else(|| "auto".into()));
    let pages = RwSignal::new(Vec::<StatusPage>::new());
    spawn_local(async move {
        match api::get::<Vec<StatusPage>>("/api/status-pages").await {
            Ok(p) => pages.set(p),
            Err(e) => toast_error(e),
        }
    });
    let zone_options = move |head: (&str, String), current: Signal<String>| {
        let list = std::iter::once((head.0.to_string(), head.1)).chain(zones.with_value(|z| z.iter().map(|z| (z.clone(), z.clone())).collect::<Vec<_>>()));
        options(list.collect(), current)
    };
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        local_set("timezone", &display_tz.get_untracked());
        ctx.save(None, |_| ());
    };
    let text = move |key: &'static str| {
        view! {
            <input id=key class="form-control" autocomplete="new-password" prop:value=move || ctx.str(key)
                on:input=move |ev| ctx.set(key, event_target_value(&ev))/>
        }
    };
    view! {
        <form class="my-4" autocomplete="off" on:submit=submit>
            <div class="mb-4">
                <label for="display-timezone" class="form-label">{move || t("Display Timezone")}</label>
                <select id="display-timezone" class="form-select" prop:value=move || display_tz.get()
                    on:change=move |ev| display_tz.set(event_target_value(&ev))>
                    {move || zone_options(("auto", format!("{}: {}", t("Auto"), guess_timezone())), Signal::derive(move || display_tz.get()))}
                </select>
            </div>
            <div class="mb-4">
                <label for="server-timezone" class="form-label">{move || t("Server Timezone")}</label>
                <select id="server-timezone" class="form-select" prop:value=move || ctx.str("serverTimezone")
                    on:change=move |ev| ctx.set("serverTimezone", event_target_value(&ev))>
                    {move || zone_options(("UTC", "UTC".into()), Signal::derive(move || ctx.str("serverTimezone")))}
                </select>
            </div>
            <div class="mb-4">
                <label class="form-label">{move || t("Search Engine Visibility")}</label>
                <RadioPair name="searchEngineIndex" yes="Allow indexing" no="Discourage search engines from indexing site"
                    value=Signal::derive(move || ctx.bool("searchEngineIndex"))
                    on_set=move |v| ctx.set("searchEngineIndex", v)/>
            </div>
            <div class="mb-4">
                <label class="form-label">{move || t("Entry Page")}</label>
                <div class="form-check">
                    <input id="entry-dashboard" class="form-check-input" type="radio" name="entryPage"
                        prop:checked=move || ctx.str("entryPage") == "dashboard"
                        on:change=move |_| ctx.set("entryPage", "dashboard")/>
                    <label class="form-check-label" for="entry-dashboard">{move || t("Dashboard")}</label>
                </div>
                <For each=move || pages.get() key=|p| p.id let:p>
                    {
                        let value = format!("statusPage-{}", p.slug);
                        let v2 = value.clone();
                        let id = format!("entry-sp-{}", p.id);
                        view! {
                            <div class="form-check">
                                <input id=id.clone() class="form-check-input" type="radio" name="entryPage"
                                    prop:checked=move || ctx.str("entryPage") == value
                                    on:change=move |_| ctx.set("entryPage", v2.clone())/>
                                <label class="form-check-label" for=id>"Status Page - " {p.title}</label>
                            </div>
                        }
                    }
                </For>
            </div>
            <div class="mb-4">
                <label class="form-label" for="primaryBaseURL">{move || t("Primary Base URL")}</label>
                <div class="input-group mb-3">
                    <input id="primaryBaseURL" class="form-control" placeholder="https://" pattern="https?://.+"
                        autocomplete="new-password" prop:value=move || ctx.str("primaryBaseURL")
                        on:input=move |ev| ctx.set("primaryBaseURL", event_target_value(&ev))/>
                    <button class="btn btn-outline-primary" type="button" on:click=move |_| {
                        if let Some(origin) = web_sys::window().and_then(|w| w.location().origin().ok()) {
                            ctx.set("primaryBaseURL", origin);
                        }
                    }>{move || t("Auto Get")}</button>
                </div>
            </div>
            <div class="mb-4">
                <label class="form-label" for="steamAPIKey">{move || t("Steam API Key")}</label>
                <input id="steamAPIKey" type="password" class="form-control" autocomplete="new-password"
                    prop:value=move || ctx.str("steamAPIKey") on:input=move |ev| ctx.set("steamAPIKey", event_target_value(&ev))/>
                <div class="form-text">
                    {move || t("For monitoring a Steam Game Server you need a Steam Web-API key. You can register your API key here: ")}
                    <a href="https://steamcommunity.com/dev" target="_blank" rel="noopener">{move || t("https://steamcommunity.com/dev")}</a>
                </div>
            </div>
            <div class="mb-4">
                <label class="form-label">{move || t("Enable NSCD (Name Service Cache Daemon) for caching all DNS requests")}</label>
                <RadioPair name="nscd" yes="Enable" no="Disable" value=Signal::derive(move || ctx.bool("nscd"))
                    on_set=move |v| ctx.set("nscd", v)/>
            </div>
            <div class="mb-4">
                <label class="form-label" for="chromeExecutable">{move || t("Chrome/Chromium Executable")}</label>
                {text("chromeExecutable")}
                <div class="form-text">
                    {move || t("For Docker users, if Chromium is not yet installed, it may take a few minutes to install and display the test result. It takes up 1GB of disk space.")}
                </div>
            </div>
            <div>
                <button class="btn btn-primary" type="submit">{move || t("Save")}</button>
            </div>
        </form>
    }
}
