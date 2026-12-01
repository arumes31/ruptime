//! Settings > About (upstream components/settings/About.vue). OWNER: web-admin agent.
use crate::api;
use crate::components::toast::toast_error;
use crate::i18n::t;
use kuma_core::ServerInfo;
use leptos::prelude::*;
use leptos::task::spawn_local;

#[component]
pub fn AboutSettings() -> impl IntoView {
    let info = RwSignal::new(ServerInfo::default());
    spawn_local(async move {
        match api::get::<ServerInfo>("/api/server-info").await {
            Ok(i) => info.set(i),
            Err(e) => toast_error(e),
        }
    });
    view! {
        <div class="d-flex justify-content-center align-items-center my-4">
            <div class="text-center">
                <h1 class="fs-4 title">{move || t("ruptime")}</h1>
                <div class="version">{move || format!("Version: {}", info.with(|i| i.version.clone()))}</div>
                {move || info.with(|i| i.latest_version.clone().filter(|l| *l != i.version)).map(|l| view! {
                    <div class="mt-1 update-link">{format!("Latest version: {l}")}</div>
                })}
                <div class="my-3">
                    {move || t("A Rust rewrite of ")}
                    <a href="https://github.com/louislam/uptime-kuma" target="_blank" rel="noopener">{move || t("Uptime Kuma")}</a>
                    {move || t(" by Louis Lam and contributors (MIT License).")}
                </div>
            </div>
        </div>
    }
}
