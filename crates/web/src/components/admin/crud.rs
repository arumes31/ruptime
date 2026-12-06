//! List + add/edit dialog over one REST collection (docker hosts, remote browsers, proxies). OWNER: web-admin agent.
use crate::api;
use crate::components::confirm::confirm;
use crate::components::modal::Modal;
use crate::components::toast::{toast_error, toast_result, toast_success};
use crate::i18n::t;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

pub trait CrudItem: Clone + Default + Serialize + DeserializeOwned + Send + Sync + 'static {
    fn id(&self) -> i64;
    fn label(&self) -> String;
    /// JSON sent on create/update/test.
    fn body(&self) -> Value {
        serde_json::to_value(self).unwrap_or(Value::Null)
    }
}

#[component]
pub fn CrudList<T: CrudItem>(
    // The &'static str props below are i18n keys.
    /// e.g. "/api/docker-hosts"
    endpoint: &'static str,
    /// POST endpoint answering `{msg}`, if the item can be tested.
    #[prop(optional)]
    test_endpoint: Option<&'static str>,
    description: &'static str,
    empty: &'static str,
    add_label: &'static str,
    delete_msg: &'static str,
    new_item: fn() -> T,
    form: fn(RwSignal<T>) -> AnyView,
) -> impl IntoView {
    let list = RwSignal::new(Vec::<T>::new());
    let load = move || {
        spawn_local(async move {
            match api::get::<Vec<T>>(endpoint).await {
                Ok(l) => list.set(l),
                Err(e) => toast_error(e),
            }
        })
    };
    load();
    let open = RwSignal::new(false);
    let edit = RwSignal::new(T::default());
    let processing = RwSignal::new(false);
    let show = move |t: T| {
        edit.set(t);
        open.set(true);
    };
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let item = edit.get_untracked();
        processing.set(true);
        spawn_local(async move {
            let res = if item.id() == 0 {
                api::post::<_, T>(endpoint, &item.body()).await
            } else {
                api::put::<_, T>(&format!("{endpoint}/{}", item.id()), &item.body()).await
            };
            processing.set(false);
            let res = toast_result(res, &t("Saved."));
            if res.is_ok() {
                open.set(false);
                load();
            }
        });
    };
    let remove = move |_| {
        let id = edit.get_untracked().id();
        spawn_local(async move {
            if !confirm(t(delete_msg)).await {
                return;
            }
            let res = api::delete(&format!("{endpoint}/{id}")).await;
            let res = toast_result(res, &t("successDeleted"));
            if res.is_ok() {
                open.set(false);
                load();
            }
        });
    };
    let test = move |_| {
        let Some(url) = test_endpoint else { return };
        let body = edit.get_untracked().body();
        processing.set(true);
        spawn_local(async move {
            let res = api::post::<_, Value>(url, &body).await;
            processing.set(false);
            match res {
                Ok(v) => toast_success(
                    v.get("msg")
                        .and_then(Value::as_str)
                        .map(String::from)
                        .unwrap_or_else(|| t("OK")),
                ),
                Err(e) => toast_error(e),
            }
        });
    };
    view! {
        <div class="my-4">
            <p>{move || t(description)}</p>
            <p>{move || list.with(Vec::is_empty).then(|| t(empty))}</p>
            <ul class="list-group mb-3">
                {move || list.get().into_iter().map(|item| {
                    let label = item.label();
                    view! {
                        <li class="list-group-item">
                            {label}<br/>
                            <a href="#" on:click=move |ev| { ev.prevent_default(); show(item.clone()) }>{move || t("Edit")}</a>
                        </li>
                    }
                }).collect_view()}
            </ul>
            <button class="btn btn-primary me-2" type="button" on:click=move |_| show(new_item())>{move || t(add_label)}</button>
            <Modal show=open title=Signal::derive(move || t(add_label))>
                <form on:submit=submit>
                    {form(edit)}
                    <div class="d-flex gap-2">
                        <Show when=move || edit.with(|t| t.id() != 0)>
                            <button type="button" class="btn btn-danger" disabled=move || processing.get() on:click=remove>{move || t("Delete")}</button>
                        </Show>
                        {test_endpoint.map(|_| view! {
                            <button type="button" class="btn btn-warning" disabled=move || processing.get() on:click=test>{move || t("Test")}</button>
                        })}
                        <button type="submit" class="btn btn-primary" disabled=move || processing.get()>{move || t("Save")}</button>
                    </div>
                </form>
            </Modal>
        </div>
    }
}

/// Labeled text input bound to a string field of the edited item.
pub fn text_input<T: CrudItem>(
    edit: RwSignal<T>,
    id: &'static str,
    label: &'static str,
    ty: &'static str,
    get: fn(&T) -> String,
    set: fn(&mut T, String),
) -> impl IntoView {
    view! {
        <div class="mb-3">
            <label for=id class="form-label">{move || t(label)}</label>
            <input id=id type=ty class="form-control" required=ty != "password" autocomplete="new-password"
                prop:value=move || edit.with(get) on:input=move |ev| edit.update(|t| set(t, event_target_value(&ev)))/>
        </div>
    }
}
