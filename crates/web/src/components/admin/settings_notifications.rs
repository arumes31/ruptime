//! Settings > Notifications (upstream components/settings/Notifications.vue + NotificationDialog.vue).
//! OWNER: web-admin agent.
use super::common::{
    add_expiry_day, options, settings_ctx, unique_default_name, webpush_subscribe,
};
use crate::api;
use crate::components::confirm::confirm;
use crate::components::field_form::{FieldForm, apply_defaults, validate};
use crate::components::icons::Icon;
use crate::components::modal::Modal;
use crate::components::notification_dialog::{ChannelRules, ProviderExtras, form_fields};
use crate::components::toast::{toast_error, toast_result, toast_success};
use crate::i18n::t;
use crate::state::{local_get, local_set};
use leptos::prelude::*;
use leptos::task::spawn_local;
use ruptime_core::{JsonMap, Notification, ProviderInfo};
use serde_json::Value;

/// Body for POST/PUT: `apply_existing` is skip_serializing on the DTO, so it is added by hand.
fn notification_body(n: &Notification) -> Value {
    let mut v = serde_json::to_value(n).unwrap_or(Value::Null);
    if let Value::Object(m) = &mut v {
        m.insert("apply_existing".into(), n.apply_existing.into());
    }
    v
}

#[component]
pub fn NotificationsSettings() -> impl IntoView {
    let list = RwSignal::new(Vec::<Notification>::new());
    let providers = RwSignal::new(Vec::<ProviderInfo>::new());
    let load = move || {
        spawn_local(async move {
            match api::get::<Vec<Notification>>("/api/notifications").await {
                Ok(l) => list.set(l),
                Err(e) => toast_error(e),
            }
        })
    };
    load();
    spawn_local(async move {
        match api::get::<Vec<ProviderInfo>>("/api/notification-providers").await {
            Ok(mut p) => {
                p.sort_by_key(|p| p.name.to_lowercase());
                providers.set(p)
            }
            Err(e) => toast_error(e),
        }
    });

    let open = RwSignal::new(false);
    let edit = RwSignal::new(Notification::default());
    let config = RwSignal::new(JsonMap::new());
    let processing = RwSignal::new(false);
    let provider_name = move |id: &str| {
        providers
            .with_untracked(|p| p.iter().find(|p| p.id == id).map(|p| p.name.clone()))
            .unwrap_or_else(|| id.to_string())
    };
    let existing_names =
        move || list.with_untracked(|l| l.iter().map(|n| n.name.clone()).collect::<Vec<_>>());
    // "My <Provider> Alert (n)" in the current language.
    let default_name = move |provider: &str| {
        unique_default_name(
            &t("defaultNotificationName"),
            &provider_name(provider),
            &existing_names(),
        )
    };
    let show = move |n: Option<Notification>| {
        let n = n.unwrap_or_else(|| {
            let provider = providers.with_untracked(|p| {
                p.iter()
                    .find(|p| p.id == "telegram")
                    .or(p.first())
                    .map(|p| p.id.clone())
                    .unwrap_or_default()
            });
            Notification {
                name: default_name(&provider),
                provider,
                active: true,
                ..Default::default()
            }
        });
        config.set(n.config.clone());
        edit.set(Notification {
            apply_existing: false,
            ..n
        });
        open.set(true);
    };
    let change_provider = move |to: String| {
        let old_default = default_name(&edit.get_untracked().provider);
        edit.update(|n| {
            if n.name.is_empty() || n.name == old_default {
                n.name = default_name(&to);
            }
            n.provider = to;
        });
    };
    let provider_fields = move |id: &str| {
        providers.with_untracked(|p| {
            p.iter()
                .find(|p| p.id == id)
                .map(|p| p.fields.clone())
                .unwrap_or_default()
        })
    };
    let current = move || {
        let mut n = Notification {
            config: config.get_untracked(),
            ..edit.get_untracked()
        };
        // Upstream fills provider defaults for new notifications only; an edit keeps what was stored.
        if n.id == 0 {
            apply_defaults(&provider_fields(&n.provider), &mut n.config);
        }
        n
    };
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let n = current();
        if let Err(e) = validate(&provider_fields(&n.provider), &n.config) {
            toast_error(e);
            return;
        }
        processing.set(true);
        spawn_local(async move {
            let body = notification_body(&n);
            let res = if n.id == 0 {
                api::post::<_, Notification>("/api/notifications", &body).await
            } else {
                api::put::<_, Notification>(&format!("/api/notifications/{}", n.id), &body).await
            };
            processing.set(false);
            let res = toast_result(res, &t("Saved."));
            if res.is_ok() {
                open.set(false);
                load();
            }
        });
    };
    let test = move |_| {
        let n = current();
        processing.set(true);
        spawn_local(async move {
            let res =
                api::post::<_, Value>("/api/notifications/test", &notification_body(&n)).await;
            processing.set(false);
            match res {
                Ok(v) => toast_success(
                    v.get("msg")
                        .and_then(Value::as_str)
                        .map(String::from)
                        .unwrap_or_else(|| t("Sent Successfully.")),
                ),
                Err(e) => toast_error(e),
            }
        });
    };
    let remove = move |_| {
        let id = edit.get_untracked().id;
        spawn_local(async move {
            if !confirm(t("deleteNotificationMsg")).await {
                return;
            }
            let res = api::delete(&format!("/api/notifications/{id}")).await;
            let res = toast_result(res, &t("successDeleted"));
            if res.is_ok() {
                open.set(false);
                load();
            }
        });
    };
    // Apprise is an external CLI on the server; the dialog says whether it is there (upstream Apprise.vue).
    let apprise = RwSignal::new(None::<bool>);
    let is_apprise = move || edit.with(|n| n.provider.eq_ignore_ascii_case("apprise"));
    Effect::new(move |_| {
        if open.get() && is_apprise() && apprise.get_untracked().is_none() {
            spawn_local(async move {
                if let Ok(v) = api::get::<Value>("/api/apprise").await {
                    apprise.set(v.get("installed").and_then(Value::as_bool));
                }
            });
        }
    });
    let fields = Signal::derive(move || {
        let id = edit.with(|n| n.provider.clone());
        let fields = providers.with(|p| {
            p.iter()
                .find(|p| p.id == id)
                .map(|p| p.fields.clone())
                .unwrap_or_default()
        });
        form_fields(&id, fields)
    });

    view! {
        <div class="notification-list my-4">
            <p>{move || t(if list.with(Vec::is_empty) { "Not available, please setup." } else { "notificationDescription" })}</p>
            <ul class="list-group mb-3">
                <For each=move || list.get() key=|n| (n.id, n.name.clone(), n.provider.clone(), n.is_default) let:n>
                    {
                        let id = n.id;
                        let provider = n.provider.clone();
                        let provider_name = move || providers.with(|p| {
                            p.iter().find(|x| x.id == provider).map_or_else(|| provider.clone(), |x| x.name.clone())
                        });
                        view! {
                            <li class="list-group-item d-flex align-items-center justify-content-between gap-2">
                                <div class="flex-grow-1">
                                    <strong>{n.name.clone()}</strong>
                                    {n.is_default.then(|| view! { <span class="badge bg-primary ms-2">{move || t("Default")}</span> })}
                                    <div class="small text-muted">{provider_name}</div>
                                </div>
                                <button type="button" class="btn btn-sm btn-normal" on:click=move |_| {
                                    // Look up the current row: a kept keyed row would hold a stale config.
                                    if let Some(n) = list.with_untracked(|l| l.iter().find(|x| x.id == id).cloned()) {
                                        show(Some(n))
                                    }
                                }>{move || t("Edit")}</button>
                            </li>
                        }
                    }
                </For>
            </ul>
            <button class="btn btn-primary me-2" type="button" on:click=move |_| show(None)>{move || t("Setup Notification")}</button>
        </div>
        <div class="my-4 pt-4">
            <h5 class="my-4 settings-subheading">{move || t("monitorToastMessagesLabel")}</h5>
            <p>{move || t("monitorToastMessagesDescription")}</p>
            <ToastTimeout key="toastErrorTimeout" default_secs=-1/>
            <ToastTimeout key="toastSuccessTimeout" default_secs=20/>
        </div>
        <ExpiryDays key="tlsExpiryNotifyDays" title="settingsCertificateExpiry" description="certificationExpiryDescription"/>
        <ExpiryDays key="domainExpiryNotifyDays" title="settingsDomainExpiry" description="domainExpiryDescription"/>

        <Modal show=open title=Signal::derive(|| t("Setup Notification"))>
            <form on:submit=submit>
                <div class="mb-3">
                    <label for="notification-type" class="form-label">{move || t("Notification Type")}</label>
                    <select id="notification-type" class="form-select" prop:value=move || edit.with(|n| n.provider.clone())
                        on:change=move |ev| change_provider(event_target_value(&ev))>
                        {move || options(providers.with(|p| p.iter().map(|p| (p.id.clone(), p.name.clone())).collect()),
                            Signal::derive(move || edit.with(|n| n.provider.clone())))}
                    </select>
                </div>
                <div class="mb-3">
                    <label for="notification-name" class="form-label">{move || t("Friendly Name")}</label>
                    <input id="notification-name" class="form-control" required prop:value=move || edit.with(|n| n.name.clone())
                        on:input=move |ev| edit.update(|n| n.name = event_target_value(&ev))/>
                </div>
                <Show when=move || edit.with(|n| n.provider.eq_ignore_ascii_case("webpush"))>
                    <div class="mb-3">
                        <button type="button" class="btn btn-outline-primary" disabled=move || processing.get() on:click=move |_| {
                            processing.set(true);
                            spawn_local(async move {
                                let res = webpush_subscribe().await;
                                processing.set(false);
                                if let Ok(sub) = toast_result(res, &t("Subscribed")) {
                                    config.update(|c| {
                                        c.insert("subscription".into(), sub);
                                    });
                                }
                            });
                        }>{move || t("Subscribe this browser")}</button>
                        <div class="form-text">{move || if config.with(|c| c.get("subscription").is_some_and(|s| s.get("endpoint").is_some())) {
                            t("This browser is subscribed.")
                        } else {
                            t("Allow notifications in this browser to receive Web Push alerts.")
                        }}</div>
                    </div>
                </Show>
                <FieldForm fields value=config/>
                <ProviderExtras provider=Signal::derive(move || edit.with(|n| n.provider.clone())) config/>
                <ChannelRules provider=Signal::derive(move || edit.with(|n| n.provider.clone())) config/>
                <Show when=is_apprise>
                    <p class="mb-3">
                        // "Status: {0}" with the state element in place of {0}.
                        {move || t("Status:").split("{0}").next().unwrap_or_default().to_string()}
                        {move || match apprise.get() {
                            Some(true) => view! { <span class="text-primary">{t("appriseInstalled")}</span> }.into_any(),
                            Some(false) => {
                                let msg = t("appriseNotInstalled");
                                let (before, after) = msg.split_once("{0}").unwrap_or((&msg, ""));
                                view! {
                                    <span class="text-danger">
                                        {before.to_string()}
                                        <a href="https://github.com/caronc/apprise" target="_blank" rel="noopener noreferrer">{t("Read more")}</a>
                                        {after.to_string()}
                                    </span>
                                }.into_any()
                            }
                            None => ().into_any(),
                        }}
                    </p>
                </Show>
                <div class="mb-3 form-check form-switch">
                    <input id="notification-default" type="checkbox" class="form-check-input"
                        prop:checked=move || edit.with(|n| n.is_default)
                        on:change=move |ev| edit.update(|n| n.is_default = event_target_checked(&ev))/>
                    <label class="form-check-label" for="notification-default">{move || t("Default enabled")}</label>
                    <div class="form-text">{move || t("This notification will be enabled by default for new monitors.")}</div>
                </div>
                <div class="mb-3 form-check">
                    <input id="notification-apply" type="checkbox" class="form-check-input"
                        prop:checked=move || edit.with(|n| n.apply_existing)
                        on:change=move |ev| edit.update(|n| n.apply_existing = event_target_checked(&ev))/>
                    <label class="form-check-label" for="notification-apply">{move || t("Apply on all existing monitors")}</label>
                </div>
                <div class="d-flex gap-2">
                    <Show when=move || edit.with(|n| n.id != 0)>
                        <button type="button" class="btn btn-danger" disabled=move || processing.get() on:click=remove>{move || t("Delete")}</button>
                    </Show>
                    <button type="button" class="btn btn-warning" disabled=move || processing.get() on:click=test>{move || t("Test")}</button>
                    <button type="submit" class="btn btn-primary" disabled=move || processing.get()>{move || t("Save")}</button>
                </div>
            </form>
        </Modal>
    }
}

/// Seconds a toast stays, kept in localStorage under upstream's key in milliseconds (-1 = until closed); the
/// toast component reads it. The key doubles as the label's i18n key.
#[component]
fn ToastTimeout(key: &'static str, default_secs: i64) -> impl IntoView {
    let stored = local_get(key).and_then(|v| v.trim().parse::<i64>().ok());
    let secs = RwSignal::new(stored.map_or(default_secs, |ms| if ms > 0 { ms / 1000 } else { ms }));
    let on_input = move |ev: leptos::ev::Event| {
        if let Ok(v) = event_target_value(&ev).trim().parse::<i64>() {
            secs.set(v);
            local_set(
                key,
                &(if v > 0 { v.saturating_mul(1000) } else { v }).to_string(),
            );
        }
    };
    view! {
        <div class="my-4">
            <label for=key class="form-label">{move || t(key)}</label>
            <input id=key type="number" class="form-control" min="-1" step="1" prop:value=move || secs.get().to_string()
                on:input=on_input/>
        </div>
    }
}

/// Editor for a list of day counts stored in a settings key.
#[component]
fn ExpiryDays(key: &'static str, title: &'static str, description: &'static str) -> impl IntoView {
    let ctx = settings_ctx();
    let input = RwSignal::new(String::new());
    let days = move || -> Vec<i64> {
        ctx.get(key)
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default()
    };
    let add = move || {
        let mut d = days();
        if add_expiry_day(&mut d, &input.get_untracked()) {
            ctx.set(key, d);
            input.set(String::new());
        }
    };
    view! {
        <div class="my-4 pt-4">
            <h5 class="my-4 settings-subheading">{move || t(title)}</h5>
            <p>{move || t(description)}</p>
            <div class="mt-1 mb-3 ps-2 cert-exp-days">
                {move || days().into_iter().map(|day| view! {
                    <div class="d-flex align-items-center justify-content-between cert-exp-day-row py-2">
                        <span>{move || crate::i18n::tn("days", day)}</span>
                        <button type="button" class="btn btn-outline-danger ms-2 py-1" title=move || t("Remove the expiry notification")
                            on:click=move |_| ctx.set(key, days().into_iter().filter(|d| *d != day).collect::<Vec<_>>())><Icon name="x"/></button>
                    </div>
                }).collect_view()}
            </div>
            <div class="input-group mb-3">
                <input type="number" min="1" step="1" class="form-control" placeholder=move || crate::i18n::tn("days", 1) bind:value=input
                    on:keydown=move |ev| if ev.key() == "Enter" { ev.prevent_default(); add() }/>
                <button type="button" class="btn btn-outline-primary" title=move || t("Add a new expiry notification day") on:click=move |_| add()><Icon name="plus"/></button>
            </div>
            <button class="btn btn-primary" type="button" on:click=move |_| ctx.save(None, |_| ())>{move || t("Save")}</button>
        </div>
    }
}
