//! Settings > General (upstream components/settings/General.vue). OWNER: web-admin agent.
use super::common::{guess_timezone, options, settings_ctx, timezone_list};
use crate::api;
use crate::components::toast::{toast_error, toast_success};
use crate::i18n::t;
use crate::state::{local_get, local_set};
use leptos::prelude::*;
use leptos::task::spawn_local;
use ruptime_core::StatusPage;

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
    let date_format = RwSignal::new(local_get("dateFormat").unwrap_or_default());
    let pages = RwSignal::new(Vec::<StatusPage>::new());
    let is_container = Memo::new(move |_| {
        crate::state::app()
            .server_info
            .with(|i| i.as_ref().is_some_and(|i| i.is_container))
    });
    spawn_local(async move {
        match api::get::<Vec<StatusPage>>("/api/status-pages").await {
            Ok(p) => pages.set(p),
            Err(e) => toast_error(e),
        }
    });
    let zone_options = move |head: (&str, String), current: Signal<String>| {
        let list = std::iter::once((head.0.to_string(), head.1)).chain(
            zones.with_value(|z| z.iter().map(|z| (z.clone(), z.clone())).collect::<Vec<_>>()),
        );
        options(list.collect(), current)
    };
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        local_set("timezone", &display_tz.get_untracked());
        local_set("dateFormat", &date_format.get_untracked());
        ctx.save(None, |_| ());
    };
    let test_chrome = move |_| {
        let body = serde_json::json!({ "executable": ctx.str("chromeExecutable") });
        spawn_local(async move {
            match api::post::<_, serde_json::Value>("/api/chrome/test", &body).await {
                Ok(v) => toast_success(v["msg"].as_str().unwrap_or_default()),
                Err(e) => toast_error(e),
            }
        });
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
                <label for="date-format" class="form-label">{move || t("Date and number format")}</label>
                <select id="date-format" class="form-select" prop:value=move || date_format.get()
                    on:change=move |ev| date_format.set(event_target_value(&ev))>
                    <option value="">{move || t("dateFormatIso")}</option>
                    <option value="locale">{move || t("dateFormatLocale")}</option>
                </select>
                <div class="form-text">{move || t("dateFormatHelp")}</div>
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
                                <label class="form-check-label" for=id>{move || t("Status Page")} " - " {p.title}</label>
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
                    <a href="https://steamcommunity.com/dev" target="_blank" rel="noopener">"https://steamcommunity.com/dev"</a>
                </div>
            </div>
            <div class="mb-4">
                <label class="form-label" for="globalpingApiToken">{move || t("Globalping API Token")}</label>
                <input id="globalpingApiToken" type="password" class="form-control" autocomplete="new-password"
                    prop:value=move || ctx.str("globalpingApiToken") on:input=move |ev| ctx.set("globalpingApiToken", event_target_value(&ev))/>
                <div class="form-text">
                    {move || crate::i18n::tf("globalpingApiTokenDescription", &["https://dash.globalping.io"])}
                </div>
            </div>
            <Show when=move || is_container.get()>
            <div class="mb-4">
                <label class="form-label">{move || t("enableNSCD")}</label>
                <RadioPair name="nscd" yes="Enable" no="Disable" value=Signal::derive(move || ctx.bool("nscd"))
                    on_set=move |v| ctx.set("nscd", v)/>
            </div>
            </Show>
            <div class="mb-4">
                <label class="form-label">{move || t("Prometheus API")}</label>
                <div class="form-check form-switch">
                    <input id="prometheusApiEnabled" class="form-check-input" type="checkbox"
                        prop:checked=move || ctx.bool("prometheusApiEnabled") on:change=move |ev| ctx.set("prometheusApiEnabled", event_target_checked(&ev))/>
                    <label class="form-check-label" for="prometheusApiEnabled">{move || t("Enable")}</label>
                </div>
                <div class="form-text">{move || t("prometheusApiDescription")}</div>
            </div>
            <div class="mb-4">
                <label class="form-label">"API" <span class="badge bg-warning ms-1">"Alpha"</span></label>
                <div class="form-check form-switch">
                    <input id="apiEnabled" class="form-check-input" type="checkbox"
                        prop:checked=move || ctx.bool("apiEnabled") on:change=move |ev| ctx.set("apiEnabled", event_target_checked(&ev))/>
                    <label class="form-check-label" for="apiEnabled">{move || t("Enable")}</label>
                </div>
                <div class="form-text">{move || t("restApiDescription")}</div>
                <Show when=move || ctx.bool("apiEnabled")>
                    <div class="form-text">
                        {move || t("apiDocumentation")} ": "
                        <a href="/api/docs" target="_blank" rel="noopener">"/api/docs"</a>
                    </div>
                </Show>
            </div>
            <div class="mb-4">
                <label class="form-label" for="chromeExecutable">{move || t("chromeExecutable")}</label>
                <div class="input-group mb-3">
                    <input id="chromeExecutable" class="form-control" autocomplete="new-password"
                        placeholder=move || t("chromeExecutableAutoDetect") prop:value=move || ctx.str("chromeExecutable")
                        on:input=move |ev| ctx.set("chromeExecutable", event_target_value(&ev))/>
                    <button class="btn btn-outline-primary" type="button" on:click=test_chrome>{move || t("Test")}</button>
                </div>
                <div class="form-text">{move || t("chromeExecutableDescription")}</div>
            </div>
            <div>
                <button class="btn btn-primary" type="submit">{move || t("Save")}</button>
            </div>
        </form>
    }
}
