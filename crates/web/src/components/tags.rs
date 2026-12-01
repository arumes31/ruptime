//! Tag badge and the monitor tag picker (upstream Tag.vue / TagsManager.vue).
use leptos::prelude::*;
use ruptime_core::{MonitorTag, Tag};

use super::icons::Icon;
use super::toast::toast_error;
use crate::i18n::t;
use crate::{api, state};

/// Upstream colour presets (TagsManager.vue colorOptions).
pub const TAG_COLORS: &[(&str, &str)] = &[
    ("Gray", "#4B5563"),
    ("Red", "#DC2626"),
    ("Orange", "#D97706"),
    ("Green", "#059669"),
    ("Blue", "#2563EB"),
    ("Indigo", "#4F46E5"),
    ("Purple", "#7C3AED"),
    ("Pink", "#DB2777"),
];

/// `name` or `name:value` on the tag colour.
#[component]
pub fn TagBadge(
    #[prop(into)] name: String,
    #[prop(into)] color: String,
    #[prop(optional, into)] value: String,
) -> impl IntoView {
    let text = if value.is_empty() {
        name
    } else {
        format!("{name}:{value}")
    };
    view! { <span class="tag" style=format!("background-color:{color}")>{text}</span> }
}

/// Edit the tags of a monitor. New tags are created on the server when added.
#[component]
pub fn TagPicker(value: RwSignal<Vec<MonitorTag>>) -> impl IntoView {
    let s = state::app();
    // "" = nothing chosen, "new" = create a tag, otherwise the tag id.
    let choice = RwSignal::new(String::new());
    let new_name = RwSignal::new(String::new());
    let new_color = RwSignal::new(TAG_COLORS[0].1.to_string());
    let tag_value = RwSignal::new(String::new());
    let busy = RwSignal::new(false);

    let add = move |_| {
        let val = tag_value.get_untracked().trim().to_string();
        let pick = choice.get_untracked();
        let push = move |tag: Tag| {
            let dup =
                value.with_untracked(|v| v.iter().any(|m| m.tag_id == tag.id && m.value == val));
            if dup {
                toast_error(t("Tag with this name already exist."));
                return;
            }
            value.update(|v| {
                v.push(MonitorTag {
                    tag_id: tag.id,
                    name: tag.name,
                    color: tag.color,
                    value: val.clone(),
                    ..Default::default()
                })
            });
            tag_value.set(String::new());
        };
        if pick == "new" {
            let name = new_name.get_untracked().trim().to_string();
            if name.is_empty() {
                return;
            }
            if s.tags
                .with_untracked(|tags| tags.iter().any(|t| t.name == name))
            {
                toast_error(t("Tag with this name already exist."));
                return;
            }
            busy.set(true);
            let body = Tag {
                name,
                color: new_color.get_untracked(),
                ..Default::default()
            };
            leptos::task::spawn_local(async move {
                match api::post::<_, Tag>("/api/tags", &body).await {
                    Ok(tag) => {
                        s.tags.update(|tags| tags.push(tag.clone()));
                        new_name.set(String::new());
                        choice.set(tag.id.to_string());
                        push(tag);
                    }
                    Err(e) => toast_error(e),
                }
                busy.set(false);
            });
        } else if let Ok(id) = pick.parse::<i64>()
            && let Some(tag) = s
                .tags
                .with_untracked(|tags| tags.iter().find(|t| t.id == id).cloned())
        {
            push(tag);
        }
    };

    view! {
        <div class="tag-picker">
            <div class="tag-list">
                {move || value.get().into_iter().enumerate().map(|(i, m)| view! {
                    <span class="tag" style=format!("background-color:{}", m.color)>
                        {if m.value.is_empty() { m.name.clone() } else { format!("{}:{}", m.name, m.value) }}
                        <button type="button" class="tag-remove" title=move || t("Remove")
                            on:click=move |_| value.update(|v| { if i < v.len() { v.remove(i); } })>
                            <Icon name="x" size=12/>
                        </button>
                    </span>
                }).collect::<Vec<_>>()}
            </div>
            <div class="tag-add">
                <select class="form-select" prop:value=move || choice.get()
                    on:change=move |e| choice.set(event_target_value(&e))>
                    <option value="">{move || t("Add Tags")}</option>
                    {move || s.tags.get().into_iter().map(|tag| view! {
                        <option value=tag.id.to_string()>{tag.name.clone()}</option>
                    }).collect::<Vec<_>>()}
                    <option value="new">{move || t("Add New Tag")}</option>
                </select>
                <Show when=move || choice.get() == "new">
                    <input class="form-control" placeholder=move || t("Name") prop:value=move || new_name.get()
                        on:input=move |e| new_name.set(event_target_value(&e))/>
                    <select class="form-select" prop:value=move || new_color.get()
                        on:change=move |e| new_color.set(event_target_value(&e))>
                        {TAG_COLORS.iter().map(|(n, c)| view! { <option value=*c>{t(n)}</option> }).collect::<Vec<_>>()}
                    </select>
                    <input type="color" class="form-color" title=move || t("Color") prop:value=move || new_color.get()
                        on:input=move |e| new_color.set(event_target_value(&e))/>
                </Show>
                <input class="form-control" placeholder=move || t("value (optional)") prop:value=move || tag_value.get()
                    on:input=move |e| tag_value.set(event_target_value(&e))/>
                <button type="button" class="btn btn-secondary" disabled=move || busy.get() || choice.get().is_empty()
                    on:click=add>{move || t("Add")}</button>
            </div>
        </div>
    }
}
