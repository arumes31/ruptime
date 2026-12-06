//! Settings > About (upstream components/settings/About.vue). OWNER: web-admin agent.
use crate::api;
use crate::components::toast::toast_error;
use crate::i18n::t;
use leptos::prelude::*;
use leptos::task::spawn_local;
use ruptime_core::ServerInfo;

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
                <h1 class="fs-4 title">"ruptime"</h1>
                <div class="version">{move || format!("{}: {}", t("Version"), info.with(|i| i.version.clone()))}</div>
                {move || info.with(|i| i.latest_version.clone().filter(|l| *l != i.version)).map(|l| view! {
                    <div class="mt-1 update-link">{format!("{}: {l}", t("Latest Version"))}</div>
                })}
                <div class="my-3">
                    <a href="https://github.com/arumes31/ruptime" target="_blank" rel="noopener">"ruptime"</a>
                    {move || t(": self-hosted uptime monitoring in Rust (MIT License). Includes work by Louis Lam and contributors.")}
                </div>
            </div>
        </div>
    }
}
