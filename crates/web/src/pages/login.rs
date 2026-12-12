//! Login with optional 2FA token step (upstream components/Login.vue). OWNER: web-core agent.
use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::hooks::{use_navigate, use_query_map};
use ruptime_core::{AuthStatus, LoginRequest, LoginResponse};

use crate::i18n::t;
use crate::{api, state};

#[component]
pub fn Login() -> impl IntoView {
    let navigate = use_navigate();
    let entra_enabled = RwSignal::new(false);
    {
        let navigate = navigate.clone();
        leptos::task::spawn_local(async move {
            if let Ok(st) = api::get::<AuthStatus>("/api/auth/status").await {
                entra_enabled.set(st.entra_enabled);
                let replace = NavigateOptions {
                    replace: true,
                    ..Default::default()
                };
                if st.setup_required {
                    navigate("/setup", replace);
                } else if st.logged_in {
                    state::app().auth.set(Some(st));
                    navigate("/dashboard", replace);
                }
            }
        });
    }
    let username = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let token = RwSignal::new(String::new());
    let remember = RwSignal::new(true);
    let token_required = RwSignal::new(false);
    let processing = RwSignal::new(false);
    // A refused Microsoft sign-in comes back as /login?entra_error=<code>; only known codes are shown,
    // so a crafted link cannot put its own text on this page.
    let error = RwSignal::new(
        use_query_map()
            .with_untracked(|q| q.get("entra_error"))
            .map(|code| entra_error_key(&code).to_string()),
    );

    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let navigate = navigate.clone();
        let body = LoginRequest {
            username: username.get_untracked(),
            password: password.get_untracked(),
            remember: remember.get_untracked(),
            token: token_required
                .get_untracked()
                .then(|| token.get_untracked().trim().to_string()),
        };
        processing.set(true);
        leptos::task::spawn_local(async move {
            match api::post::<_, LoginResponse>("/api/auth/login", &body).await {
                Ok(LoginResponse::Ok { me }) => {
                    error.set(None);
                    state::init_server_timezone().await;
                    state::app().auth.set(Some(AuthStatus {
                        setup_required: false,
                        logged_in: true,
                        me: Some(me),
                        ..Default::default()
                    }));
                    navigate("/dashboard", NavigateOptions::default());
                }
                Ok(LoginResponse::TwoFactorRequired) => {
                    error.set(None);
                    token_required.set(true);
                }
                Err(e) => error.set(Some(e)),
            }
            processing.set(false);
        });
    };

    view! {
        <div class="form-container">
            <form class="auth-form" aria-label=move || t("Login") on:submit=submit>
                <div class="auth-logo"><img src="/logo.png" width="160" height="152" alt="ruptime"/></div>
                <Show when=move || !token_required.get()>
                    <div class="mb-3">
                        <label class="form-label" for="login-user">{move || t("Username")}</label>
                        <input id="login-user" type="text" class="form-control" autocomplete="username" required
                            prop:value=move || username.get() on:input=move |e| username.set(event_target_value(&e))/>
                    </div>
                    <div class="mb-3">
                        <label class="form-label" for="login-pass">{move || t("Password")}</label>
                        <input id="login-pass" type="password" class="form-control" autocomplete="current-password" required
                            prop:value=move || password.get() on:input=move |e| password.set(event_target_value(&e))/>
                    </div>
                </Show>
                <Show when=move || token_required.get()>
                    <div class="mb-3">
                        <label class="form-label" for="otp">{move || t("Token")}</label>
                        <input id="otp" type="text" maxlength="6" class="form-control" placeholder="123456"
                            autocomplete="one-time-code" inputmode="numeric" required autofocus
                            prop:value=move || token.get() on:input=move |e| token.set(event_target_value(&e))/>
                    </div>
                </Show>
                <div class="mb-3 form-check">
                    <input id="remember" type="checkbox" class="form-check-input" prop:checked=move || remember.get()
                        on:change=move |e| remember.set(event_target_checked(&e))/>
                    <label class="form-check-label" for="remember">{move || t("Remember me")}</label>
                </div>
                <button class="btn btn-primary w-100" type="submit" disabled=move || processing.get()>{move || t("Login")}</button>
                <Show when=move || entra_enabled.get() && !token_required.get()>
                    // rel=external: a full page load, the server redirects to Microsoft.
                    <a class="btn btn-outline-secondary w-100 mt-2" href="/auth/entra/login" rel="external">
                        {move || t("Sign in with Microsoft")}
                    </a>
                    <div class="form-text text-center">{move || t("entraRememberNote")}</div>
                </Show>
                {move || error.get().map(|e| view! { <div class="alert alert-danger mt-3" role="alert">{t(&e)}</div> })}
            </form>
        </div>
    }
}

/// Translation key for an `entra_error` code from the server.
fn entra_error_key(code: &str) -> &'static str {
    match code {
        "expired" => "entraErrorExpired",
        "denied" => "entraErrorDenied",
        "no_role" => "entraErrorNoRole",
        "disabled" => "entraErrorDisabled",
        "no_account" => "entraErrorNoAccount",
        "bound_other" => "entraErrorBoundOther",
        "twofa" => "entraErrorTwofa",
        "rate_limited" => "entraErrorRateLimited",
        "unavailable" => "entraErrorUnavailable",
        "no_identity" | "no_name" => "entraErrorNoIdentity",
        _ => "entraErrorFailed",
    }
}
