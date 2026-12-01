//! Settings > Reverse Proxy (upstream components/settings/ReverseProxy.vue, without Cloudflare Tunnel).
//! OWNER: web-admin agent.
use super::common::settings_ctx;
use crate::i18n::t;
use leptos::prelude::*;

#[component]
pub fn ReverseProxySettings() -> impl IntoView {
    let ctx = settings_ctx();
    let radio = move |id: &'static str, label: &'static str, v: bool| {
        view! {
            <div class="form-check">
                <input id=id class="form-check-input" type="radio" name="trustProxy"
                    prop:checked=move || ctx.bool("trustProxy") == v on:change=move |_| ctx.set("trustProxy", v)/>
                <label class="form-check-label" for=id>{label}</label>
            </div>
        }
    };
    view! {
        <div class="my-4">
            <h4 class="mt-4">{move || t("Other Software")}</h4>
            <div>
                {move || t("For example: nginx, Apache and Traefik.")}<br/>
                {move || t("Please read ")}
                <a href="https://github.com/louislam/uptime-kuma/wiki/Reverse-Proxy" target="_blank" rel="noopener">
                    {move || t("https://github.com/louislam/uptime-kuma/wiki/Reverse-Proxy")}
                </a>{move || t(".")}
            </div>
            <h4 class="my-4">{move || t("HTTP Headers")}</h4>
            <div class="my-3">
                <label class="form-label">{move || t("Trust Proxy")}</label>
                {radio("trustProxyYes", "Yes", true)}
                {radio("trustProxyNo", "No", false)}
                <div class="form-text">
                    {move || t("Trust 'X-Forwarded-*' headers. If you want to get the correct client IP and your Uptime Kuma is behind a proxy such as Nginx or Apache, you should enable this.")}
                </div>
            </div>
            <button class="btn btn-primary" type="button" on:click=move |_| ctx.save(None, |_| ())>{move || t("Save")}</button>
        </div>
    }
}
