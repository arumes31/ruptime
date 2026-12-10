//! Settings with sub-pages under /settings/:page (upstream pages/Settings.vue). OWNER: web-admin agent.
use crate::components::admin::common::SettingsCtx;
use crate::components::admin::*;
use crate::components::layout::Layout;
use crate::i18n::t;
use leptos::prelude::*;
use leptos_router::components::{A, Redirect};
use leptos_router::hooks::use_params_map;

const MENU: &[(&str, &str)] = &[
    ("general", "General"),
    ("appearance", "Appearance"),
    ("notifications", "Notifications"),
    ("reverse-proxy", "Reverse Proxy"),
    ("tags", "Tags"),
    ("monitor-history", "Monitor History"),
    ("docker-hosts", "Docker Hosts"),
    ("remote-browsers", "Remote Browsers"),
    ("security", "Security"),
    ("api-keys", "API Keys"),
    ("mcp", "MCP"),
    ("audit-log", "Audit log"),
    ("proxies", "Proxies"),
    ("backup", "Backup"),
    ("about", "About"),
];

#[component]
pub fn Settings() -> impl IntoView {
    view! { <Layout><SettingsPage/></Layout> }
}

#[component]
fn SettingsPage() -> impl IntoView {
    let ctx = SettingsCtx::new();
    provide_context(ctx);
    let params = use_params_map();
    let page = move || params.with(|p| p.get("page")).unwrap_or_default();
    let content = move || {
        let page = page();
        if page.is_empty() {
            return view! { <Redirect path="/settings/general"/> }.into_any();
        }
        let title = MENU
            .iter()
            .find(|(k, _)| *k == page)
            .map(|(_, t)| *t)
            .unwrap_or_default();
        view! {
            <div class="settings-content-header">{move || t(title)}</div>
            // Sub-pages read settings once they are loaded.
            <Show when=move || ctx.loaded.get()>{sub_page(&page)}</Show>
        }
        .into_any()
    };
    view! {
        <div>
            <h1 class="mb-3">{move || t("Settings")}</h1>
            <div class="shadow-box shadow-box-settings">
                <div class="row">
                    <div class="settings-menu col-lg-3 col-md-5">
                        {MENU.iter().map(|(key, title)| view! {
                            <A href=format!("/settings/{key}")><div class="menu-item">{move || t(title)}</div></A>
                        }).collect_view()}
                    </div>
                    <div class="settings-content col-lg-9 col-md-7">
                        <div class="mx-3">{content}</div>
                    </div>
                </div>
            </div>
        </div>
    }
}

fn sub_page(page: &str) -> AnyView {
    match page {
        "general" => view! { <settings_general::GeneralSettings/> }.into_any(),
        "appearance" => view! { <settings_appearance::AppearanceSettings/> }.into_any(),
        "notifications" => view! { <settings_notifications::NotificationsSettings/> }.into_any(),
        "reverse-proxy" => view! { <settings_reverse_proxy::ReverseProxySettings/> }.into_any(),
        "tags" => view! { <settings_tags::TagsSettings/> }.into_any(),
        "monitor-history" => view! { <settings_history::MonitorHistorySettings/> }.into_any(),
        "docker-hosts" => view! { <settings_docker::DockerSettings/> }.into_any(),
        "remote-browsers" => {
            view! { <settings_remote_browsers::RemoteBrowsersSettings/> }.into_any()
        }
        "security" => view! { <settings_security::SecuritySettings/> }.into_any(),
        "api-keys" => view! { <settings_api_keys::ApiKeysSettings/> }.into_any(),
        "mcp" => view! { <settings_mcp::McpSettings/> }.into_any(),
        "audit-log" => view! { <settings_audit::AuditLogSettings/> }.into_any(),
        "proxies" => view! { <settings_proxies::ProxiesSettings/> }.into_any(),
        "backup" => view! { <settings_backup::BackupSettings/> }.into_any(),
        "about" => view! { <settings_about::AboutSettings/> }.into_any(),
        _ => view! { <p>{move || t("Page not found.")}</p> }.into_any(),
    }
}
