//! Create / edit one notification in a dialog (upstream components/NotificationDialog.vue), for pages that must
//! not navigate away, e.g. the monitor form. Settings > Notifications has its own list-bound copy.
//!
//! ```ignore
//! <NotificationDialog show=open editing=current on_saved=move |n: Notification| { ... }/>
//! ```
use leptos::prelude::*;
use leptos::task::spawn_local;
use ruptime_core::{JsonMap, Notification};
use serde_json::Value;

use super::admin::common::{unique_default_name, webpush_subscribe};
use super::confirm::confirm;
use super::field_form::{FieldForm, apply_defaults, validate};
use super::modal::Modal;
use super::toast::{toast_error, toast_result, toast_success};
use crate::i18n::t;
use crate::{api, state};

/// Body for POST/PUT/test: `apply_existing` is skip_serializing on the DTO, so it is added by hand.
fn body(n: &Notification) -> Value {
    let mut v = serde_json::to_value(n).unwrap_or(Value::Null);
    if let Value::Object(m) = &mut v {
        m.insert("apply_existing".into(), n.apply_existing.into());
    }
    v
}

#[component]
pub fn NotificationDialog(
    show: RwSignal<bool>,
    /// The notification to edit; `None` starts a new one.
    #[prop(into)]
    editing: Signal<Option<Notification>>,
    /// Called with the stored notification after a successful save.
    #[prop(into)]
    on_saved: Callback<Notification>,
) -> impl IntoView {
    let s = state::app();
    let edit = RwSignal::new(Notification::default());
    let config = RwSignal::new(JsonMap::new());
    let processing = RwSignal::new(false);
    let provider_name = move |id: &str| {
        s.providers
            .with_untracked(|p| p.iter().find(|p| p.id == id).map(|p| p.name.clone()))
            .unwrap_or_else(|| id.to_string())
    };
    // Upstream's default name, e.g. "My Telegram Alert (1)", with the first unused number.
    let default_name = move |provider: &str| {
        let existing = s
            .notifications
            .with_untracked(|l| l.iter().map(|n| n.name.clone()).collect::<Vec<_>>());
        untrack(|| {
            unique_default_name(
                &t("defaultNotificationName"),
                &provider_name(provider),
                &existing,
            )
        })
    };
    let provider_fields = move |id: &str| {
        s.providers.with(|p| {
            p.iter()
                .find(|p| p.id == id)
                .map(|p| p.fields.clone())
                .unwrap_or_default()
        })
    };
    // (Re)fill the form every time the dialog opens.
    Effect::new(move |_| {
        if !show.get() {
            return;
        }
        let n = editing.get_untracked().unwrap_or_else(|| {
            // Upstream starts on Telegram.
            let provider = s.providers.with_untracked(|p| {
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
    });
    let change_provider = move |to: String| {
        let old_default = default_name(&edit.get_untracked().provider);
        edit.update(|n| {
            if n.name.is_empty() || n.name == old_default {
                n.name = default_name(&to);
            }
            n.provider = to;
        });
    };
    let current = move || {
        let mut n = Notification {
            config: config.get_untracked(),
            ..edit.get_untracked()
        };
        let fields = untrack(|| provider_fields(&n.provider));
        // Defaults fill new notifications only; a stored config is sent as it is.
        if n.id == 0 {
            apply_defaults(&fields, &mut n.config);
        }
        (n, fields)
    };
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        // The dialog's form must not submit a form around it.
        ev.stop_propagation();
        let (n, fields) = current();
        if let Err(e) = validate(&fields, &n.config) {
            toast_error(e);
            return;
        }
        processing.set(true);
        spawn_local(async move {
            let res = if n.id == 0 {
                api::post::<_, Notification>("/api/notifications", &body(&n)).await
            } else {
                api::put::<_, Notification>(&format!("/api/notifications/{}", n.id), &body(&n))
                    .await
            };
            processing.set(false);
            if let Ok(saved) = toast_result(res, &t("Saved.")) {
                state::reload_notifications().await;
                show.set(false);
                on_saved.run(saved);
            }
        });
    };
    let test = move |_| {
        let (n, _) = current();
        processing.set(true);
        spawn_local(async move {
            let res = api::post::<_, Value>("/api/notifications/test", &body(&n)).await;
            processing.set(false);
            match res {
                Ok(v) => toast_success(
                    v.get("msg")
                        .and_then(Value::as_str)
                        .map(str::to_string)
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
            if toast_result(res, &t("successDeleted")).is_ok() {
                state::reload_notifications().await;
                show.set(false);
            }
        });
    };
    let fields = Signal::derive(move || provider_fields(&edit.with(|n| n.provider.clone())));
    let providers = move || {
        let mut list = s.providers.get();
        list.sort_by_key(|p| p.name.to_lowercase());
        list
    };

    view! {
        <Modal show=show title=Signal::derive(|| t("Setup Notification"))>
            <form on:submit=submit>
                <div class="mb-3">
                    <label for="nd-type" class="form-label">{move || t("Notification Type")}</label>
                    <select id="nd-type" class="form-select" on:change=move |ev| change_provider(event_target_value(&ev))>
                        {move || providers().into_iter().map(|p| {
                            let id = p.id.clone();
                            view! { <option value=p.id.clone() selected=move || edit.with(|n| n.provider == id)>{p.name.clone()}</option> }
                        }).collect::<Vec<_>>()}
                    </select>
                </div>
                <div class="mb-3">
                    <label for="nd-name" class="form-label">{move || t("Friendly Name")}</label>
                    <input id="nd-name" class="form-control" required prop:value=move || edit.with(|n| n.name.clone())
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
                    </div>
                </Show>
                <FieldForm fields=fields value=config/>
                <div class="mb-3 form-check">
                    <input id="nd-default" type="checkbox" class="form-check-input"
                        prop:checked=move || edit.with(|n| n.is_default)
                        on:change=move |ev| edit.update(|n| n.is_default = event_target_checked(&ev))/>
                    <label class="form-check-label" for="nd-default">{move || t("Default enabled")}</label>
                    <div class="form-text">{move || t("enableDefaultNotificationDescription")}</div>
                </div>
                <div class="mb-3 form-check">
                    <input id="nd-apply" type="checkbox" class="form-check-input"
                        prop:checked=move || edit.with(|n| n.apply_existing)
                        on:change=move |ev| edit.update(|n| n.apply_existing = event_target_checked(&ev))/>
                    <label class="form-check-label" for="nd-apply">{move || t("Apply on all existing monitors")}</label>
                </div>
                <div class="btn-row">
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
