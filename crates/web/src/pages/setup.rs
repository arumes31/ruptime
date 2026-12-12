//! First-run admin account (upstream pages/Setup.vue). OWNER: web-core agent.
use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::hooks::use_navigate;
use ruptime_core::{AuthStatus, Me, SetupRequest};

use crate::components::toast::toast_success;
use crate::i18n::{LANGUAGES, locale, set_locale, t};
use crate::{api, state};

#[component]
pub fn Setup() -> impl IntoView {
    let navigate = use_navigate();
    {
        let navigate = navigate.clone();
        leptos::task::spawn_local(async move {
            if let Ok(st) = api::get::<AuthStatus>("/api/auth/status").await
                && !st.setup_required
            {
                navigate(
                    "/",
                    NavigateOptions {
                        replace: true,
                        ..Default::default()
                    },
                );
            }
        });
    }
    let username = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let repeat = RwSignal::new(String::new());
    let processing = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);

    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if password.get_untracked() != repeat.get_untracked() {
            error.set(Some(t("PasswordsDoNotMatch")));
            return;
        }
        let navigate = navigate.clone();
        let body = SetupRequest {
            username: username.get_untracked().trim().to_string(),
            password: password.get_untracked(),
        };
        processing.set(true);
        leptos::task::spawn_local(async move {
            match api::post::<_, Me>("/api/auth/setup", &body).await {
                Ok(me) => {
                    toast_success(t("successAdded"));
                    state::init_server_timezone().await;
                    state::app().auth.set(Some(AuthStatus {
                        setup_required: false,
                        logged_in: true,
                        me: Some(me),
                        ..Default::default()
                    }));
                    navigate("/dashboard", NavigateOptions::default());
                }
                Err(e) => error.set(Some(e)),
            }
            processing.set(false);
        });
    };

    view! {
        <div class="form-container">
            <form class="auth-form" on:submit=submit>
                <div class="auth-logo">
                    <img src="/logo.png" width="160" height="152" alt="ruptime"/>
                </div>
                <p class="text-center">{move || t("Create your admin account")}</p>
                <div class="mb-3">
                    <label class="form-label" for="language">{move || t("Language")}</label>
                    <select id="language" class="form-select" prop:value=locale
                        on:change=move |e| set_locale(&event_target_value(&e))>
                        {LANGUAGES.iter().map(|(c, n)| view! { <option value=*c prop:selected=move || locale() == *c>{*n}</option> }).collect::<Vec<_>>()}
                    </select>
                </div>
                <div class="mb-3">
                    <label class="form-label" for="setup-user">{move || t("Username")}</label>
                    <input id="setup-user" class="form-control" autocomplete="username" required
                        prop:value=move || username.get() on:input=move |e| username.set(event_target_value(&e))/>
                </div>
                <div class="mb-3">
                    <label class="form-label" for="setup-pass">{move || t("Password")}</label>
                    <input id="setup-pass" type="password" class="form-control" autocomplete="new-password" required
                        prop:value=move || password.get() on:input=move |e| password.set(event_target_value(&e))/>
                </div>
                <div class="mb-3">
                    <label class="form-label" for="setup-repeat">{move || t("Repeat Password")}</label>
                    <input id="setup-repeat" type="password" class="form-control" autocomplete="new-password" required
                        prop:value=move || repeat.get() on:input=move |e| repeat.set(event_target_value(&e))/>
                </div>
                <button class="btn btn-primary w-100" type="submit" disabled=move || processing.get()>{move || t("Create")}</button>
                {move || error.get().map(|e| view! { <div class="alert alert-danger mt-3" role="alert">{e}</div> })}
            </form>
        </div>
    }
}
