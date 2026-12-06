//! Settings > Reverse Proxy (upstream components/settings/ReverseProxy.vue). OWNER: web-admin agent.
use std::time::Duration;

use super::common::settings_ctx;
use crate::api;
use crate::components::modal::Modal;
use crate::components::toast::toast_error;
use crate::i18n::{t, tf};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Deserialize;
use serde_json::{Value, json};

/// `GET /api/cloudflared` (upstream's `cloudflared_*` socket events in one object).
#[derive(Deserialize, Default, Clone, PartialEq)]
#[serde(default, rename_all = "camelCase")]
struct Cloudflared {
    installed: Option<bool>,
    running: bool,
    token: Option<String>,
    message: Option<String>,
    error_message: Option<String>,
}

/// Cloudflare Tunnel part. No socket events here: the state is polled while the tab is open.
#[component]
fn CloudflareTunnel() -> impl IntoView {
    let ctx = settings_ctx();
    let state = RwSignal::new(Cloudflared::default());
    let token = RwSignal::new(String::new());
    let loaded = StoredValue::new(false);
    let refresh = move || {
        spawn_local(async move {
            if let Ok(s) = api::get::<Cloudflared>("/api/cloudflared").await {
                // The token input is only filled from the server once, so polling does not overwrite typing.
                if !loaded.get_value() || s.running {
                    token.set(s.token.clone().unwrap_or_default());
                    loaded.set_value(true);
                }
                state.set(s);
            }
        })
    };
    refresh();
    if let Ok(h) = set_interval_with_handle(refresh, Duration::from_secs(3)) {
        on_cleanup(move || h.clear());
    }
    let running = move || state.with(|s| s.running);
    let start = move |_| {
        let body = json!({ "token": token.get_untracked() });
        spawn_local(async move {
            if let Err(e) = api::post::<_, Value>("/api/cloudflared/start", &body).await {
                toast_error(e);
            }
            refresh();
        });
    };
    let remove_token = move |_| {
        spawn_local(async move {
            if let Err(e) = api::delete("/api/cloudflared/token").await {
                toast_error(e);
            }
            token.set(String::new());
            refresh();
        });
    };
    let confirm_stop = RwSignal::new(false);
    let password = RwSignal::new(String::new());
    let stop = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let body = json!({ "currentPassword": password.get_untracked() });
        spawn_local(async move {
            match api::post::<_, Value>("/api/cloudflared/stop", &body).await {
                Ok(_) => {
                    confirm_stop.set(false);
                    password.set(String::new());
                }
                Err(e) => toast_error(e),
            }
            refresh();
        });
    };
    let error_message = move || state.with(|s| s.error_message.clone().filter(|m| !m.is_empty()));
    let install_hint = move || {
        let text = tf("wayToGetCloudflaredURL", &["\u{0}"]);
        let (before, after) = text.split_once('\u{0}').unwrap_or((&text, ""));
        view! {
            <p>
                {before.to_string()}
                <a href="https://developers.cloudflare.com/cloudflare-one/connections/connect-apps/install-and-setup/installation/"
                    target="_blank" rel="noopener">{t("cloudflareWebsite")}</a>
                {after.to_string()}
            </p>
        }
    };
    view! {
        <h4 class="mt-4">"Cloudflare Tunnel"</h4>
        <div class="my-3">
            <div>
                "cloudflared: "
                {move || match state.with(|s| s.installed) {
                    Some(true) => Some(view! { <span class="text-primary">{t("Installed")}</span> }.into_any()),
                    Some(false) => Some(view! { <span class="text-danger">{t("Not installed")}</span> }.into_any()),
                    None => None,
                }}
            </div>
            <div>
                {move || t("Status")} ": "
                {move || if running() {
                    view! { <span class="text-primary">{t("Running")}</span> }.into_any()
                } else {
                    view! { <span class="text-danger">{t("Not running")}</span> }.into_any()
                }}
            </div>
            {move || error_message().map(|m| view! {
                <div class="mt-3">
                    {t("Message:")}
                    <textarea class="form-control" readonly prop:value=m></textarea>
                </div>
            })}
            {move || (state.with(|s| s.installed) == Some(false)).then(install_hint)}
        </div>
        <Show when=move || state.with(|s| s.installed == Some(true))>
            <div class="mb-2">
                <div class="mb-4">
                    <label class="form-label" for="cloudflareTunnelToken">"Cloudflare Tunnel " {move || t("Token")}</label>
                    <input id="cloudflareTunnelToken" type="password" class="form-control" autocomplete="new-password"
                        readonly=running bind:value=token/>
                    <div class="form-text">
                        <Show when=move || !token.with(String::is_empty) && !running()>
                            <div class="mb-3">
                                <button type="button" class="btn btn-link p-0" on:click=remove_token>{move || t("Remove Token")}</button>
                            </div>
                        </Show>
                        {move || t("Don't know how to get the token? Please read the guide:")}<br/>
                        <a href="https://github.com/louislam/uptime-kuma/wiki/Reverse-Proxy-with-Cloudflare-Tunnel" target="_blank" rel="noopener">
                            "https://github.com/louislam/uptime-kuma/wiki/Reverse-Proxy-with-Cloudflare-Tunnel"
                        </a>
                    </div>
                </div>
                <Show when=move || !running() fallback=move || view! {
                    <button class="btn btn-danger" type="button" on:click=move |_| confirm_stop.set(true)>
                        {move || t("Stop")} " cloudflared"
                    </button>
                }>
                    <button class="btn btn-primary" type="button" on:click=start>{move || t("Start")} " cloudflared"</button>
                </Show>
            </div>
        </Show>
        <Modal show=confirm_stop title=Signal::derive(|| t("Confirm"))>
            <form on:submit=stop>
                <p>{move || t("The current connection may be lost if you are currently connecting via Cloudflare Tunnel. Are you sure want to stop it? Type your current password to confirm it.")}</p>
                <p class="mt-2">{move || t("disableCloudflaredNoAuthMsg")}</p>
                <Show when=move || !ctx.bool("disableAuth")>
                    <div class="mb-3">
                        <label for="current-password2" class="form-label">{move || t("Current Password")}</label>
                        <input id="current-password2" type="password" class="form-control" required bind:value=password/>
                    </div>
                </Show>
                <div class="d-flex gap-2">
                    <button type="submit" class="btn btn-danger">{move || t("Stop")} " cloudflared"</button>
                    <button type="button" class="btn btn-secondary" on:click=move |_| confirm_stop.set(false)>{move || t("Cancel")}</button>
                </div>
            </form>
        </Modal>
    }
}

#[component]
pub fn ReverseProxySettings() -> impl IntoView {
    let ctx = settings_ctx();
    let radio = move |id: &'static str, label: &'static str, v: bool| {
        view! {
            <div class="form-check">
                <input id=id class="form-check-input" type="radio" name="trustProxy"
                    prop:checked=move || ctx.bool("trustProxy") == v on:change=move |_| ctx.set("trustProxy", v)/>
                <label class="form-check-label" for=id>{move || t(label)}</label>
            </div>
        }
    };
    view! {
        <div class="my-4">
            <CloudflareTunnel/>
            <h4 class="mt-4">{move || t("Other Software")}</h4>
            <div>
                {move || t("For example: nginx, Apache and Traefik.")}<br/>
                {move || t("Please read")} " "
                <a href="https://github.com/arumes31/ruptime#reverse-proxy" target="_blank" rel="noopener">
                    {move || t("the reverse proxy notes in the README")}
                </a>"."
            </div>
            <h4 class="my-4">{move || t("HTTP Headers")}</h4>
            <div class="my-3">
                <label class="form-label">{move || t("Trust Proxy")}</label>
                {radio("trustProxyYes", "Yes", true)}
                {radio("trustProxyNo", "No", false)}
                <div class="form-text">
                    {move || t("Trust 'X-Forwarded-*' headers. If you want to get the correct client IP and your ruptime is behind a proxy such as Nginx or Apache, you should enable this.")}
                </div>
            </div>
            <button class="btn btn-primary" type="button" on:click=move |_| ctx.save(None, |_| ())>{move || t("Save")}</button>
        </div>
    }
}
