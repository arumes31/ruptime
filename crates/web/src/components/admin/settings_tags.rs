//! Settings > Tags (upstream components/settings/Tags.vue + TagEditDialog.vue). OWNER: web-admin agent.
use crate::api;
use crate::components::confirm::confirm;
use crate::components::modal::Modal;
use crate::components::tags::TAG_COLORS;
use crate::components::toast::{toast_error, toast_result};
use crate::i18n::t;
use leptos::prelude::*;
use leptos::task::spawn_local;
use ruptime_core::Tag;

#[component]
pub fn TagsSettings() -> impl IntoView {
    let tags = RwSignal::new(Vec::<Tag>::new());
    let load = move || {
        spawn_local(async move {
            match api::get::<Vec<Tag>>("/api/tags").await {
                Ok(t) => tags.set(t),
                Err(e) => toast_error(e),
            }
        })
    };
    load();
    let open = RwSignal::new(false);
    let edit = RwSignal::new(Tag::default());
    let show = move |t: Tag| {
        edit.set(t);
        open.set(true);
    };
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let t = edit.get_untracked();
        if t.name.trim().is_empty() || t.color.is_empty() {
            toast_error("Name and color are required");
            return;
        }
        if tags.with_untracked(|l| l.iter().any(|x| x.id != t.id && x.name == t.name)) {
            toast_error("Tag with this name already exist.");
            return;
        }
        spawn_local(async move {
            let res = if t.id == 0 {
                api::post::<_, Tag>("/api/tags", &t).await
            } else {
                api::put::<_, Tag>(&format!("/api/tags/{}", t.id), &t).await
            };
            let res = toast_result(res, "Saved.");
            if res.is_ok() {
                open.set(false);
                load();
            }
        });
    };
    let remove = move |_| {
        let id = edit.get_untracked().id;
        spawn_local(async move {
            if !confirm("Are you sure want to delete this tag? Monitors associated with this tag will not be deleted.").await {
                return;
            }
            let res = api::delete(&format!("/api/tags/{id}")).await;
            let res = toast_result(res, "Deleted.");
            if res.is_ok() {
                open.set(false);
                load();
            }
        });
    };
    view! {
        <div class="my-4">
            <p>{move || tags.with(|t| t.is_empty()).then_some("No tags found.")}</p>
            <div class="tags-list mb-3">
                <For each=move || tags.get() key=|t| (t.id, t.name.clone(), t.color.clone()) let:t>
                    {
                        let tc = t.clone();
                        view! {
                            <button type="button" class="tag btn btn-sm me-2 mb-2" style=format!("background-color: {}; color: white", t.color)
                                on:click=move |_| show(tc.clone())>{t.name}</button>
                        }
                    }
                </For>
            </div>
            <button class="btn btn-primary" type="button"
                on:click=move |_| show(Tag { color: TAG_COLORS[0].1.into(), ..Tag::default() })>{move || t("Add Tags")}</button>
            <Modal show=open title=Signal::derive(move || if edit.with(|t| t.id == 0) { "Add Tags".to_string() } else { "Edit Tag".to_string() })>
                <form on:submit=submit>
                    <div class="mb-3">
                        <label class="form-label" for="tag-name">{move || t("Name")}</label>
                        <input id="tag-name" class="form-control" required prop:value=move || edit.with(|t| t.name.clone())
                            on:input=move |ev| edit.update(|t| t.name = event_target_value(&ev))/>
                    </div>
                    <div class="mb-3">
                        <label class="form-label" for="tag-color">{move || t("Color")}</label>
                        <div class="d-flex flex-wrap gap-2 mb-2">
                            {TAG_COLORS.iter().map(|(name, hex)| view! {
                                <button type="button" class="color-swatch btn btn-sm" title=move || t(name)
                                    style=format!("background-color: {hex}; width: 2rem; height: 2rem")
                                    class:active=move || edit.with(|t| t.color.eq_ignore_ascii_case(hex))
                                    on:click=move |_| edit.update(|t| t.color = (*hex).into())></button>
                            }).collect_view()}
                        </div>
                        <input id="tag-color" type="color" class="form-control form-control-color"
                            prop:value=move || edit.with(|t| t.color.clone())
                            on:input=move |ev| edit.update(|t| t.color = event_target_value(&ev).to_uppercase())/>
                    </div>
                    <div class="d-flex gap-2">
                        <Show when=move || edit.with(|t| t.id != 0)>
                            <button type="button" class="btn btn-danger" on:click=remove>{move || t("Delete")}</button>
                        </Show>
                        <button type="submit" class="btn btn-primary">{move || t("Save")}</button>
                    </div>
                </form>
            </Modal>
        </div>
    }
}
