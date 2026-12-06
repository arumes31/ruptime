//! Settings > Tags (upstream components/settings/Tags.vue + TagEditDialog.vue). OWNER: web-admin agent.
use crate::api;
use crate::components::confirm::confirm;
use crate::components::icons::Icon;
use crate::components::modal::Modal;
use crate::components::tags::TAG_COLORS;
use crate::components::toast::{toast_error, toast_result};
use crate::i18n::{t, tn};
use crate::state::app;
use leptos::prelude::*;
use leptos::task::spawn_local;
use ruptime_core::{MonitorTag, Tag};
use serde_json::json;

/// Ids of the monitors that carry a tag, in id order.
fn monitors_with_tag(tag_id: i64) -> Vec<i64> {
    app().monitors.with(|m| {
        m.values()
            .filter(|m| m.tags.iter().any(|t| t.tag_id == tag_id))
            .map(|m| m.id)
            .collect()
    })
}

/// Mirrors a saved assignment in the shared monitor list, so counts are right before the next reload.
fn apply_assignment(tag: &Tag, ids: &[i64]) {
    app().monitors.update(|all| {
        for m in all.values_mut() {
            let has = m.tags.iter().any(|t| t.tag_id == tag.id);
            if has && !ids.contains(&m.id) {
                m.tags.retain(|t| t.tag_id != tag.id);
            } else if !has && ids.contains(&m.id) {
                m.tags.push(MonitorTag {
                    monitor_id: m.id,
                    tag_id: tag.id,
                    name: tag.name.clone(),
                    color: tag.color.clone(),
                    ..Default::default()
                });
            }
        }
    });
}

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
    // Monitors assigned in the dialog, and the assignment the dialog opened with.
    let assigned = RwSignal::new(Vec::<i64>::new());
    let assigned_before = StoredValue::new(Vec::<i64>::new());
    let show = move |t: Tag| {
        let ids = if t.id == 0 {
            vec![]
        } else {
            monitors_with_tag(t.id)
        };
        assigned_before.set_value(ids.clone());
        assigned.set(ids);
        edit.set(t);
        open.set(true);
    };
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let tag = edit.get_untracked();
        if tag.name.trim().is_empty() || tag.color.is_empty() {
            toast_error(t("Name and color are required"));
            return;
        }
        if tags.with_untracked(|l| l.iter().any(|x| x.id != tag.id && x.name == tag.name)) {
            toast_error(t("Tag with this name already exist."));
            return;
        }
        let ids = assigned.get_untracked();
        spawn_local(async move {
            let res = if tag.id == 0 {
                api::post::<_, Tag>("/api/tags", &tag).await
            } else {
                api::put::<_, Tag>(&format!("/api/tags/{}", tag.id), &tag).await
            };
            let res = match res {
                // Existing tag values of the monitors are kept by the server; new ones get an empty value.
                Ok(saved) if ids != assigned_before.get_value() => api::put::<_, ()>(
                    &format!("/api/tags/{}/monitors", saved.id),
                    &json!({ "monitor_ids": ids }),
                )
                .await
                .map(|()| apply_assignment(&saved, &ids)),
                other => other.map(|_| ()),
            };
            if toast_result(res, &t("Saved.")).is_ok() {
                open.set(false);
            }
            load();
        });
    };
    let remove = move |_| {
        let id = edit.get_untracked().id;
        spawn_local(async move {
            if !confirm(t("confirmDeleteTagMsg")).await {
                return;
            }
            let res = api::delete(&format!("/api/tags/{id}")).await;
            if toast_result(res, &t("successDeleted")).is_ok() {
                apply_assignment(
                    &Tag {
                        id,
                        ..Default::default()
                    },
                    &[],
                );
                open.set(false);
                load();
            }
        });
    };
    let add_monitor = move |ev: leptos::ev::Event| {
        if let Ok(id) = event_target_value(&ev).parse::<i64>() {
            assigned.update(|a| {
                a.push(id);
                a.sort_unstable();
            })
        }
    };
    let addable = move || {
        let taken = assigned.get();
        let mut list: Vec<(i64, String)> = app().monitors.with(|m| {
            m.values()
                .filter(|m| !taken.contains(&m.id))
                .map(|m| (m.id, m.name.clone()))
                .collect()
        });
        list.sort_by_key(|(_, n)| n.to_lowercase());
        list
    };
    view! {
        <div class="my-4">
            <p>{move || tags.with(|l| l.is_empty()).then(|| t("No tags found."))}</p>
            <div class="tags-list mb-3">
                <For each=move || tags.get() key=|t| (t.id, t.name.clone(), t.color.clone()) let:tag>
                    {
                        let tc = tag.clone();
                        let id = tag.id;
                        view! {
                            <button type="button" class="tag btn btn-sm me-2 mb-2" style=format!("background-color: {}; color: white", tag.color)
                                on:click=move |_| show(tc.clone())>
                                {tag.name} " "
                                <span class="badge bg-light text-dark">{move || tn("Monitors", monitors_with_tag(id).len() as i64)}</span>
                            </button>
                        }
                    }
                </For>
            </div>
            <button class="btn btn-primary" type="button"
                on:click=move |_| show(Tag { color: TAG_COLORS[0].1.into(), ..Tag::default() })>{move || t("Add Tags")}</button>
            <Modal show=open title=Signal::derive(move || t(if edit.with(|t| t.id == 0) { "Add Tags" } else { "Edit Tag" }))>
                <form on:submit=submit>
                    <div class="mb-3">
                        <label class="form-label" for="tag-name">{move || t("Name")}</label>
                        <input id="tag-name" class="form-control" required prop:value=move || edit.with(|t| t.name.clone())
                            on:input=move |ev| edit.update(|t| t.name = event_target_value(&ev))/>
                    </div>
                    <div class="mb-3">
                        <label class="form-label" for="tag-color">{move || t("color")}</label>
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
                    <div class="mb-3">
                        <label class="form-label" for="tag-add-monitor">{move || tn("Monitors", assigned.with(Vec::len) as i64)}</label>
                        <div class="tag-monitors-list">
                            {move || assigned.get().into_iter().map(|id| view! {
                                <div class="d-flex align-items-center justify-content-between py-1">
                                    <span>{app().monitor_name(id)}</span>
                                    <button type="button" class="btn btn-sm btn-outline-danger ms-2" title=move || t("Remove")
                                        on:click=move |_| assigned.update(|a| a.retain(|x| *x != id))><Icon name="x"/></button>
                                </div>
                            }).collect_view()}
                        </div>
                        <select id="tag-add-monitor" class="form-select mt-2" prop:value=""
                            on:change=add_monitor>
                            <option value="">{move || t("Add a monitor")}</option>
                            {move || addable().into_iter().map(|(id, name)| view! { <option value=id.to_string()>{name}</option> }).collect_view()}
                        </select>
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
