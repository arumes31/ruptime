//! Settings > Security (upstream components/settings/Security.vue + TwoFADialog.vue). OWNER: web-admin agent.
use super::common::{qr_svg, settings_ctx};
use crate::api;
use crate::components::modal::Modal;
use crate::components::toast::{toast_error, toast_result, toast_success};
use crate::i18n::t;
use crate::state::{go_login, logout};
use kuma_core::{ChangePasswordRequest, Me, TwoFaSetup};
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::{Value, json};

#[component]
pub fn SecuritySettings() -> impl IntoView {
    let ctx = settings_ctx();
    let me = RwSignal::new(Me::default());
    let load_me = move || {
        spawn_local(async move {
            if let Ok(m) = api::get::<Me>("/api/auth/me").await {
                me.set(m);
            }
        })
    };
    load_me();
    let auth_disabled = move || ctx.bool("disableAuth");

    let current = RwSignal::new(String::new());
    let new_pw = RwSignal::new(String::new());
    let repeat = RwSignal::new(String::new());
    let mismatch = move || !repeat.get().is_empty() && new_pw.get() != repeat.get();
    let save_password = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if new_pw.get_untracked() != repeat.get_untracked() {
            return;
        }
        let body = ChangePasswordRequest {
            current_password: current.get_untracked(),
            new_password: new_pw.get_untracked(),
        };
        spawn_local(async move {
            let res = api::post::<_, ()>("/api/auth/password", &body).await;
            let res = toast_result(res, "Password has been updated successfully.");
            if res.is_ok() {
                current.set(String::new());
                new_pw.set(String::new());
                repeat.set(String::new());
            }
        });
    };
    let logout = move |_| spawn_local(logout());
    let logout_others = move |_| {
        spawn_local(async move {
            let res = api::post::<_, ()>("/api/auth/logout-others", &()).await;
            let _ = toast_result(res, "Logged out other sessions.");
        })
    };

    let disable_open = RwSignal::new(false);
    let disable_pw = RwSignal::new(String::new());
    let set_auth = move |disable: bool, pw: Option<String>| {
        ctx.set("disableAuth", disable);
        ctx.save(pw, move |ok| {
            if ok {
                disable_open.set(false);
                disable_pw.set(String::new());
            }
            // Re-enabling auth needs a fresh login.
            if ok && !disable {
                go_login();
            }
        });
    };

    view! {
        <div class="my-4">
            <Show when=move || !auth_disabled()>
                <p>
                    <button id="logout-btn" class="btn btn-danger me-2 mb-2" type="button" on:click=logout>
                        {move || format!("Log out {}", me.with(|m| m.username.clone()))}
                    </button>
                    <button class="btn btn-outline-danger me-2 mb-2" type="button" on:click=logout_others>
                        {move || t("Log out other sessions")}
                    </button>
                </p>
                <h5 class="my-4 settings-subheading">{move || t("Change Password")}</h5>
                <form class="mb-3" on:submit=save_password>
                    <div class="mb-3">
                        <label for="current-password" class="form-label">{move || t("Current Password")}</label>
                        <input id="current-password" type="password" class="form-control" autocomplete="current-password" required bind:value=current/>
                    </div>
                    <div class="mb-3">
                        <label for="new-password" class="form-label">{move || t("New Password")}</label>
                        <input id="new-password" type="password" class="form-control" autocomplete="new-password" required bind:value=new_pw/>
                    </div>
                    <div class="mb-3">
                        <label for="repeat-new-password" class="form-label">{move || t("Repeat New Password")}</label>
                        <input id="repeat-new-password" type="password" class="form-control" class:is-invalid=mismatch
                            autocomplete="new-password" required bind:value=repeat/>
                        <Show when=mismatch>
                            <div class="invalid-feedback d-block">{move || t("The repeat password does not match.")}</div>
                        </Show>
                    </div>
                    <button class="btn btn-primary" type="submit">{move || t("Update Password")}</button>
                </form>
                <h5 class="my-4 settings-subheading">{move || t("Two Factor Authentication")}</h5>
                <TwoFa me load_me/>
            </Show>

            <h5 class="my-4 settings-subheading">{move || t("Advanced")}</h5>
            <Show when=auth_disabled fallback=move || view! {
                <button id="disableAuth-btn" class="btn btn-primary me-2 mb-2" type="button" on:click=move |_| disable_open.set(true)>
                    {move || t("Disable Auth")}
                </button>
            }>
                <button id="enableAuth-btn" class="btn btn-outline-primary me-2 mb-2" type="button" on:click=move |_| set_auth(false, None)>
                    {move || t("Enable Auth")}
                </button>
            </Show>
            <Modal show=disable_open title=Signal::derive(|| t("Disable Auth"))>
                <form on:submit=move |ev| { ev.prevent_default(); set_auth(true, Some(disable_pw.get_untracked())) }>
                    <p>{move || t("Are you sure want to ")} <strong>{move || t("disable authentication")}</strong> {move || t("?")}</p>
                    <p>{move || t("It is designed for scenarios ")} <strong>{move || t("where you intend to implement third-party authentication")}</strong>
                        {move || t(" in front of Uptime Kuma such as Cloudflare Access, Authelia or other authentication mechanisms.")}</p>
                    <p>{move || t("Please use this option carefully!")}</p>
                    <div class="mb-3">
                        <label for="current-password2" class="form-label">{move || t("Current Password")}</label>
                        <input id="current-password2" type="password" class="form-control" required bind:value=disable_pw/>
                    </div>
                    <div class="d-flex gap-2">
                        <button type="submit" class="btn btn-danger">{move || t("I understand, please disable")}</button>
                        <button type="button" class="btn btn-secondary" on:click=move |_| disable_open.set(false)>{move || t("Leave")}</button>
                    </div>
                </form>
            </Modal>
        </div>
    }
}

/// 2FA setup / removal (upstream TwoFADialog.vue).
#[component]
fn TwoFa(me: RwSignal<Me>, load_me: impl Fn() + Copy + Send + Sync + 'static) -> impl IntoView {
    let open = RwSignal::new(false);
    let password = RwSignal::new(String::new());
    let token = RwSignal::new(String::new());
    let setup = RwSignal::new(None::<TwoFaSetup>);
    let processing = RwSignal::new(false);
    let reset = move || {
        password.set(String::new());
        token.set(String::new());
        setup.set(None);
    };
    let prepare = move |_| {
        processing.set(true);
        let body = json!({ "password": password.get_untracked() });
        spawn_local(async move {
            let res = api::post::<_, TwoFaSetup>("/api/auth/2fa/prepare", &body).await;
            processing.set(false);
            match res {
                Ok(s) => setup.set(Some(s)),
                Err(e) => toast_error(e),
            }
        });
    };
    let verify = move |_| {
        let body = json!({ "token": token.get_untracked() });
        spawn_local(async move {
            match api::post::<_, Value>("/api/auth/2fa/verify", &body).await {
                Ok(v) if v.get("valid").and_then(Value::as_bool) == Some(true) => {
                    toast_success("Token is valid.")
                }
                Ok(_) => toast_error("Invalid token."),
                Err(e) => toast_error(e),
            }
        });
    };
    let finish = move |enable: bool| {
        processing.set(true);
        let body = json!({ "password": password.get_untracked(), "token": token.get_untracked() });
        let url = if enable {
            "/api/auth/2fa/enable"
        } else {
            "/api/auth/2fa/disable"
        };
        spawn_local(async move {
            let res = api::post::<_, ()>(url, &body).await;
            processing.set(false);
            let res = toast_result(
                res,
                if enable {
                    "2FA enabled."
                } else {
                    "2FA disabled."
                },
            );
            if res.is_ok() {
                open.set(false);
                reset();
                load_me();
            }
        });
    };
    let qr = move || setup.with(|s| s.as_ref().map(|s| qr_svg(&s.uri)));
    view! {
        <div class="mb-4">
            <button class="btn btn-primary me-2" type="button" on:click=move |_| { reset(); open.set(true) }>{move || t("2FA Settings")}</button>
            {move || if me.with(|m| m.twofa_enabled) {
                view! { <span class="badge bg-primary">{t("Active")}</span> }.into_any()
            } else {
                view! { <span class="badge bg-secondary">{t("Inactive")}</span> }.into_any()
            }}
        </div>
        <Modal show=open title=Signal::derive(|| t("Setup 2FA"))>
            <div class="mb-3">
                <label for="twofa-password" class="form-label">{move || t("Current Password")}</label>
                <input id="twofa-password" type="password" class="form-control" autocomplete="current-password" bind:value=password/>
            </div>
            <Show when=move || !me.with(|m| m.twofa_enabled) && setup.with(Option::is_none)>
                <button type="button" class="btn btn-primary" disabled=move || processing.get() on:click=prepare>{move || t("Enable 2FA")}</button>
            </Show>
            {move || match qr() {
                Some(Ok(svg)) => view! {
                    <div class="my-3 text-center">
                        <div class="qr-code" inner_html=svg></div>
                        <p class="mt-2">{move || t("Secret: ")} <code>{setup.with(|s| s.as_ref().map(|s| s.secret.clone()))}</code></p>
                    </div>
                }.into_any(),
                Some(Err(e)) => view! { <p class="text-danger">{e}</p> }.into_any(),
                None => ().into_any(),
            }}
            <Show when=move || me.with(|m| m.twofa_enabled) || setup.with(Option::is_some)>
                <div class="mb-3">
                    <label for="twofa-token" class="form-label">{move || t("Token")}</label>
                    <input id="twofa-token" class="form-control" inputmode="numeric" maxlength="6" autocomplete="one-time-code" bind:value=token/>
                </div>
                <div class="d-flex gap-2">
                    <button type="button" class="btn btn-outline-primary" on:click=verify>{move || t("Verify Token")}</button>
                    {move || if me.with(|m| m.twofa_enabled) {
                        view! { <button type="button" class="btn btn-danger" disabled=move || processing.get() on:click=move |_| finish(false)>{move || t("Disable 2FA")}</button> }.into_any()
                    } else {
                        view! { <button type="button" class="btn btn-primary" disabled=move || processing.get() on:click=move |_| finish(true)>{move || t("Enable 2FA")}</button> }.into_any()
                    }}
                </div>
            </Show>
        </Modal>
    }
}
