//! App shell for pages behind login: auth guard, header nav, profile menu (upstream layouts/Layout.vue).
//!
//! ```ignore
//! view! { <Layout> ...page... </Layout> }
//! ```
use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::components::A;
use leptos_router::hooks::{use_location, use_navigate};
use ruptime_core::AuthStatus;

use super::icons::Icon;
use crate::i18n::{t, tf};
use crate::{api, state};

/// True when `latest` is a newer dotted version than `current` (numeric compare, pre-release suffix ignored).
pub fn is_newer(latest: &str, current: &str) -> bool {
    let parse = |s: &str| -> Vec<u64> {
        s.trim_start_matches('v')
            .split(['.', '-'])
            .take(3)
            .map(|p| p.parse().unwrap_or(0))
            .collect()
    };
    parse(latest) > parse(current)
}

/// Check `/api/auth/status` once (cached in state) and redirect to /setup or /login when needed.
fn guard() {
    let s = state::app();
    let navigate = use_navigate();
    let go = move |st: &AuthStatus| {
        if st.setup_required {
            navigate(
                "/setup",
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            );
        } else if !st.logged_in {
            navigate(
                "/login",
                NavigateOptions {
                    replace: true,
                    ..Default::default()
                },
            );
        } else {
            state::ensure_loaded();
        }
    };
    if let Some(st) = s.auth.get_untracked() {
        go(&st);
        return;
    }
    leptos::task::spawn_local(async move {
        match api::get::<AuthStatus>("/api/auth/status").await {
            Ok(st) => {
                go(&st);
                s.auth.set(Some(st));
            }
            Err(e) => super::toast::toast_error(e),
        }
    });
}

#[component]
pub fn Layout(children: ChildrenFn) -> impl IntoView {
    guard();
    let s = state::app();
    let logged_in = move || {
        s.auth
            .with(|a| a.as_ref().is_some_and(|a| a.logged_in && !a.setup_required))
    };
    let menu = RwSignal::new(false);
    let path = use_location().pathname;
    // Close the profile menu on navigation.
    Effect::new(move |_| {
        path.track();
        menu.set(false);
    });
    let initial = move || {
        state::me()
            .and_then(|m| m.username.chars().next())
            .map(|c| c.to_uppercase().to_string())
    };
    let new_version = move || {
        s.server_info.with(|i| {
            i.as_ref().and_then(|i| {
                i.latest_version
                    .as_ref()
                    .filter(|l| is_newer(l, &i.version))
                    .cloned()
            })
        })
    };
    let children = StoredValue::new(children);

    view! {
        <div class="app">
            <Show when=move || s.loaded.get() && !s.ws_connected.get()>
                <div class="lost-connection">{move || t("Cannot connect to the socket server")}</div>
            </Show>
            <header class="app-header">
                <A href="/dashboard" attr:class="brand">
                    <img src="/icon.svg" width="36" height="36" alt=""/>
                    <span class="brand-title">"ruptime"</span>
                </A>
                {move || new_version().map(|_| view! {
                    <a class="btn btn-primary btn-sm" href="https://github.com/arumes31/ruptime/releases" target="_blank" rel="noopener">
                        <Icon name="arrow-up"/>" "{move || t("New Update")}
                    </a>
                })}
                <Show when=logged_in>
                    <super::engine_health::EngineHealth/>
                    <nav class="nav-pills">
                        <A href="/dashboard" attr:class="nav-link"><Icon name="dashboard"/>" "{move || t("Dashboard")}</A>
                        <A href="/manage-status-page" attr:class="nav-link"><Icon name="stream"/>" "{move || t("Status Pages")}</A>
                        <A href="/maintenance" attr:class="nav-link"><Icon name="wrench"/>" "{move || t("Maintenance")}</A>
                        <A href="/settings/general" attr:class="nav-link"><Icon name="cog"/>" "{move || t("Settings")}</A>
                        <div class="dropdown">
                            <button type="button" class="nav-link profile-btn" title=move || t("Profile")
                                aria-haspopup="true" aria-expanded=move || menu.get().to_string()
                                on:click=move |_| menu.update(|m| *m = !*m)>
                                <span class="profile-pic">{move || initial().unwrap_or_else(|| "?".into())}</span>
                                <Icon name="chevron-down"/>
                            </button>
                            <Show when=move || menu.get()>
                                <div class="dropdown-menu" role="menu">
                                    <span class="dropdown-item-text">
                                        {move || match state::me() {
                                            Some(me) => tf("signedInDisp", &[&me.username]),
                                            None => t("signedInDispDisabled"),
                                        }}
                                    </span>
                                    <hr class="dropdown-divider"/>
                                    <A href="/maintenance" attr:class="dropdown-item"><Icon name="wrench"/>" "{move || t("Maintenance")}</A>
                                    <A href="/settings/general" attr:class="dropdown-item"><Icon name="cog"/>" "{move || t("Settings")}</A>
                                    <a class="dropdown-item" href="https://github.com/arumes31/ruptime#readme" target="_blank" rel="noopener">
                                        <Icon name="info"/>" "{move || t("Help")}
                                    </a>
                                    <Show when=move || state::me().is_some()>
                                        <button type="button" class="dropdown-item"
                                            on:click=move |_| leptos::task::spawn_local(state::logout())>
                                            <Icon name="logout"/>" "{move || t("Logout")}
                                        </button>
                                    </Show>
                                </div>
                            </Show>
                        </div>
                    </nav>
                </Show>
            </header>
            <main class="app-main">
                <Show when=logged_in fallback=|| view! { <div class="loading">"…"</div> }>
                    {children.with_value(|c| c())}
                </Show>
            </main>
            // Small screens only (CSS): upstream's bottom navigation.
            <Show when=logged_in>
                <nav class="bottom-nav">
                    <A href="/dashboard" attr:class="nav-link"><Icon name="dashboard" size=20/>{move || t("Home")}</A>
                    <A href="/list" attr:class="nav-link"><Icon name="list" size=20/>{move || t("List")}</A>
                    <A href="/manage-status-page" attr:class="nav-link"><Icon name="stream" size=20/>{move || t("Status Pages")}</A>
                    <A href="/maintenance" attr:class="nav-link"><Icon name="wrench" size=20/>{move || t("Maintenance")}</A>
                    <A href="/settings/general" attr:class="nav-link"><Icon name="cog" size=20/>{move || t("Settings")}</A>
                </nav>
            </Show>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn version_compare() {
        assert!(is_newer("2.1.0", "2.0.9"));
        assert!(!is_newer("2.0.0", "2.0.0"));
        assert!(is_newer("v3.0.0-beta.1", "2.9.9"));
        assert!(!is_newer("1.9.0", "2.0.0"));
    }
}
