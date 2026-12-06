mod api;
mod app;
mod components;
mod i18n;
mod pages;
mod state;
mod ws;

use leptos::prelude::*;

#[component]
fn Root(locale: &'static str) -> impl IntoView {
    if locale != "en" {
        i18n::set_locale(locale);
    }
    view! {
        <app::App/>
        <components::toast::ToastHost/>
        <components::confirm::ConfirmHost/>
    }
}

fn main() {
    console_error_panic_hook::set_once();
    // Create the global signals before mount, outside any reactive owner, so they are never disposed.
    let _ = state::app();
    components::toast::init();
    components::confirm::init();
    state::apply_theme();
    components::monitor_list::init();
    let locale = i18n::init();
    leptos::mount::mount_to_body(move || view! { <Root locale=locale/> });
}
