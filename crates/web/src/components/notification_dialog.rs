//! Create / edit one notification in a dialog (upstream components/NotificationDialog.vue), for pages that must
//! not navigate away, e.g. the monitor form. Settings > Notifications has its own list-bound copy.
//!
//! ```ignore
//! <NotificationDialog show=open editing=current on_saved=move |n: Notification| { ... }/>
//! ```
use leptos::prelude::*;
use leptos::task::spawn_local;
use ruptime_core::{JsonMap, Notification};
use serde_json::{Value, json};
use wasm_bindgen::JsCast;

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
    let fields = Signal::derive(move || {
        let p = edit.with(|n| n.provider.clone());
        form_fields(&p, provider_fields(&p))
    });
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
                <ProviderExtras provider=Signal::derive(move || edit.with(|n| n.provider.clone())) config/>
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

const GROUP_IDS: &str = "Whatsapp360messengerGroupIds";
const ENABLE_GROUPS: &str = "Whatsapp360messengerEnableGroups";

/// Selected group IDs: upstream's array of `{id, label}` (or of ID strings), or a legacy separated string.
fn selected_ids(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(|g| match g {
                Value::String(s) => Some(s.trim().to_string()),
                Value::Object(o) => o.get("id").map(|id| match id {
                    Value::String(s) => s.trim().to_string(),
                    v => v.to_string(),
                }),
                _ => None,
            })
            .filter(|s| !s.is_empty())
            .collect(),
        Some(Value::String(s)) => s
            .split([',', ';'])
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect(),
        _ => Vec::new(),
    }
}

/// The selection with group `id` added or removed, as upstream's `[{id, label}]`.
fn toggle_group(v: Option<&Value>, id: &str, label: &str, on: bool) -> Value {
    let mut items: Vec<Value> = match v {
        Some(Value::Array(a)) => a
            .iter()
            .map(|g| match g {
                Value::String(s) => json!({ "id": s, "label": s }),
                g => g.clone(),
            })
            .collect(),
        other => selected_ids(other)
            .into_iter()
            .map(|s| json!({ "id": s, "label": s }))
            .collect(),
    };
    items.retain(|g| selected_ids(Some(&Value::Array(vec![g.clone()]))) != [id]);
    if on {
        items.push(json!({ "id": id, "label": label }));
    }
    Value::Array(items)
}

fn token_of(c: &JsonMap) -> String {
    c.get("Whatsapp360messengerAuthToken")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// Upstream's reaction to switching group sending off: no groups, no legacy ID.
fn clear_selection(c: &mut JsonMap) {
    c.insert(GROUP_IDS.into(), json!([]));
    c.insert("Whatsapp360messengerGroupId".into(), json!(""));
}

/// Fields `FieldForm` shows: those drawn by `ProviderExtras` instead are left out.
pub fn form_fields(
    provider: &str,
    mut fields: Vec<ruptime_core::Field>,
) -> Vec<ruptime_core::Field> {
    if provider == "Whatsapp360messenger" {
        fields.retain(|f| f.key != GROUP_IDS);
    }
    fields
}

/// `(id, "id - name")` of a getGroupList response, or the translated error (upstream 360messenger.vue).
fn parse_groups(result: &Value, http_status: u16) -> Result<Vec<(String, String)>, String> {
    let as_text = |v: &Value| match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    };
    match result.pointer("/data/groups").and_then(Value::as_array) {
        Some(groups) if result.get("success").and_then(Value::as_bool) == Some(true) => {
            if groups.is_empty() {
                return Err(t("360messengerErrorNoGroups"));
            }
            Ok(groups
                .iter()
                .map(|g| {
                    let id = as_text(g.get("id").unwrap_or(&Value::Null));
                    let name = as_text(g.get("name").unwrap_or(&Value::Null));
                    (id.clone(), format!("{id} - {name}"))
                })
                .collect())
        }
        _ => {
            let status = result
                .get("statusCode")
                .filter(|v| !v.is_null())
                .map(as_text)
                .unwrap_or_else(|| http_status.to_string());
            let message = result
                .get("message")
                .map(as_text)
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| "Failed to load groups".into());
            Err(t("360messengerErrorApi")
                .replace("{statusCode}", &status)
                .replace("{message}", &message))
        }
    }
}

async fn fetch_groups(token: &str) -> Result<Vec<(String, String)>, String> {
    let generic = |e: String| t("360messengerErrorGeneric").replace("{message}", &e);
    let res =
        gloo_net::http::Request::get("https://api.360messenger.com/v2/groupChat/getGroupList")
            .header("Authorization", &format!("Bearer {token}"))
            .header("Content-Type", "application/json")
            .send()
            .await
            .map_err(|e| generic(e.to_string()))?;
    let status = res.status();
    let body: Value = res.json().await.map_err(|e| generic(e.to_string()))?;
    parse_groups(&body, status)
}

/// Provider-specific parts of the notification form that `FieldForm` cannot express. Used by both
/// notification dialogs. Currently: the live WhatsApp group picker of 360messenger.
#[component]
pub fn ProviderExtras(
    #[prop(into)] provider: Signal<String>,
    config: RwSignal<JsonMap>,
) -> impl IntoView {
    // A memo so other edits of the notification (e.g. its name) do not remount the picker.
    let is_360 = Memo::new(move |_| provider.get() == "Whatsapp360messenger");
    move || is_360.get().then(|| view! { <Messenger360Groups config/> })
}

/// Loads the account's WhatsApp groups in the browser when group sending is switched on, as upstream does,
/// and ticks them into the comma separated `Whatsapp360messengerGroupIds`.
#[component]
fn Messenger360Groups(config: RwSignal<JsonMap>) -> impl IntoView {
    let groups = RwSignal::new(Vec::<(String, String)>::new());
    let loading = RwSignal::new(false);
    let error = RwSignal::new(None::<String>);
    let enabled = Memo::new(move |_| {
        config.with(|c| {
            c.get(ENABLE_GROUPS)
                .and_then(Value::as_bool)
                .unwrap_or(false)
        })
    });
    // A failed fetch only shows the error: the saved switch and selection stay as they are.
    let load = move || {
        let token = config.with_untracked(token_of);
        error.set(None);
        if token.is_empty() {
            error.set(Some(t("360messengerErrorNoApiKey")));
            return;
        }
        loading.set(true);
        spawn_local(async move {
            let res = fetch_groups(&token).await;
            loading.set(false);
            match res {
                Ok(g) => groups.set(g),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    // The dialog mounts this on open: load the list for a saved config that sends to groups and has a key.
    if config.with_untracked(|c| {
        c.get(ENABLE_GROUPS).and_then(Value::as_bool) == Some(true) && !token_of(c).is_empty()
    }) {
        load();
    }
    // Only the user's own click on the switch (rendered by FieldForm) loads or clears; replacing the config
    // must not touch the selection.
    let handle = window_event_listener(leptos::ev::change, move |ev| {
        let Some(input) = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok())
        else {
            return;
        };
        if !input.id().starts_with(&format!("ff-{ENABLE_GROUPS}-")) {
            return;
        }
        if input.checked() {
            load();
        } else {
            config.update(clear_selection);
            groups.set(Vec::new());
            error.set(None);
        }
    });
    on_cleanup(move || handle.remove());
    let selected = move || config.with(|c| selected_ids(c.get(GROUP_IDS)));
    view! {
        <div class="mb-3">
            <Show when=move || enabled.get() && (loading.get() || !groups.with(Vec::is_empty))>
                <label class="form-label">{move || t("360messengerGroupList")}</label>
                <div class="multi-picker-list border rounded p-2" style="max-height: 400px; overflow-y: auto">
                    {move || loading.get().then(|| view! { <div class="text-muted">{t("Loading...")}</div> })}
                    {move || groups.get().into_iter().map(|(id, label)| {
                        let (id2, label2) = (id.clone(), label.clone());
                        view! {
                            <label class="form-check">
                                <input type="checkbox" class="form-check-input"
                                    prop:checked=move || selected().contains(&id)
                                    on:change=move |ev| {
                                        let on = event_target_checked(&ev);
                                        config.update(|c| {
                                            let now = toggle_group(c.get(GROUP_IDS), &id2, &label2, on);
                                            c.insert(GROUP_IDS.into(), now);
                                            // The array field replaces the legacy one, as upstream's addGroupId.
                                            c.insert("Whatsapp360messengerGroupId".into(), json!(""));
                                        });
                                    }/>
                                {label}
                            </label>
                        }
                    }).collect_view()}
                </div>
            </Show>
            {move || {
                let ids = selected();
                (enabled.get() && !ids.is_empty()).then(|| view! {
                    <div class="form-text">{format!("{}: {}", t("360messengerSelectedGroupID"), ids.join(", "))}</div>
                })
            }}
            {move || error.get().map(|e| view! { <div class="text-danger mt-1">{e}</div> })}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn group_selection() {
        let v = toggle_group(None, "1@g.us", "1@g.us - Ops", true);
        assert_eq!(v, json!([{"id": "1@g.us", "label": "1@g.us - Ops"}]));
        let v = toggle_group(Some(&v), "2", "2 - B", true);
        assert_eq!(selected_ids(Some(&v)), ["1@g.us", "2"]);
        let v = toggle_group(Some(&v), "1@g.us", "", false);
        assert_eq!(v, json!([{"id": "2", "label": "2 - B"}]));
        // Legacy string and arrays of ID strings are read too.
        assert_eq!(selected_ids(Some(&json!("a; b,"))), ["a", "b"]);
        let v = toggle_group(Some(&json!(["a", "b"])), "a", "", false);
        assert_eq!(v, json!([{"id": "b", "label": "b"}]));
        assert_eq!(
            toggle_group(Some(&json!("x")), "y", "y - Y", true),
            json!([{"id": "x", "label": "x"}, {"id": "y", "label": "y - Y"}])
        );
    }

    #[test]
    fn switching_off_clears_only_the_selection() {
        let mut c = JsonMap::new();
        c.insert(ENABLE_GROUPS.into(), json!(false));
        c.insert(GROUP_IDS.into(), json!([{"id": "1", "label": "1 - A"}]));
        c.insert("Whatsapp360messengerGroupId".into(), json!("9"));
        c.insert("Whatsapp360messengerAuthToken".into(), json!("k"));
        clear_selection(&mut c);
        assert_eq!(c.get(GROUP_IDS), Some(&json!([])));
        assert_eq!(c.get("Whatsapp360messengerGroupId"), Some(&json!("")));
        assert_eq!(token_of(&c), "k");
        assert_eq!(c.get(ENABLE_GROUPS), Some(&json!(false)));
    }

    #[test]
    fn group_list_response() {
        let ok = json!({"success": true, "data": {"groups": [{"id": "1@g.us", "name": "Ops"}, {"id": 7, "name": "N"}]}});
        assert_eq!(
            parse_groups(&ok, 200),
            Ok(vec![
                ("1@g.us".into(), "1@g.us - Ops".into()),
                ("7".into(), "7 - N".into())
            ])
        );
        let empty = json!({"success": true, "data": {"groups": []}});
        assert_eq!(
            parse_groups(&empty, 200),
            Err("No WhatsApp groups were found for this account.".into())
        );
        let bad = json!({"success": false, "statusCode": 401, "message": "Invalid token"});
        assert_eq!(
            parse_groups(&bad, 200),
            Err("Unable to load the WhatsApp group list (Error 401: Invalid token).".into())
        );
        assert_eq!(
            parse_groups(&json!({}), 500),
            Err(
                "Unable to load the WhatsApp group list (Error 500: Failed to load groups).".into()
            )
        );
    }
}
