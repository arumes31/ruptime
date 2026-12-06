//! Important-events table and a pager (upstream DashboardHome.vue / Details.vue tables).
use leptos::prelude::*;
use leptos_router::components::A;
use ruptime_core::Heartbeat;

use super::format::fmt_datetime;
use super::status_badge::StatusBadge;
use crate::i18n::t;
use crate::state;

pub const PER_PAGE: usize = 25;

/// `show_name`: add Name (and Group Name when monitors are nested) columns linking to the monitor.
#[component]
pub fn EventsTable(
    #[prop(into)] beats: Signal<Vec<Heartbeat>>,
    #[prop(optional)] show_name: bool,
) -> impl IntoView {
    let s = state::app();
    let show_group = move || {
        show_name
            && s.monitors
                .with(|m| m.values().any(|m| m.parent_id.is_some()))
    };
    let cols = move || 3 + usize::from(show_name) + usize::from(show_group());
    view! {
        <table class="table table-hover">
            <thead>
                <tr>
                    <Show when=show_group><th>{move || t("Group Name")}</th></Show>
                    {show_name.then(|| view! { <th>{move || t("Name")}</th> })}
                    <th>{move || t("Status")}</th>
                    <th>{move || t("DateTime")}</th>
                    <th>{move || t("Message")}</th>
                </tr>
            </thead>
            <tbody>
                {move || beats.get().into_iter().map(|b| {
                    let mid = b.monitor_id;
                    let parent = move || s.monitors.with(|m| m.get(&mid).and_then(|m| m.parent_id).and_then(|p| m.get(&p).map(|g| (g.id, g.name.clone()))));
                    let status = b.status;
                    view! {
                        <tr>
                            <Show when=show_group>
                                <td>{move || match parent() {
                                    Some((id, name)) => view! { <A href=format!("/dashboard/{id}")>{name}</A> }.into_any(),
                                    None => view! { <span class="text-secondary">"—"</span> }.into_any(),
                                }}</td>
                            </Show>
                            {show_name.then(|| view! {
                                <td><A href=format!("/dashboard/{mid}")>{move || s.monitor_name(mid)}</A></td>
                            })}
                            <td><StatusBadge status=Signal::derive(move || Some(status))/></td>
                            <td class="text-nowrap">{fmt_datetime(&b.time)}</td>
                            <td class="msg">{b.msg.clone()}</td>
                        </tr>
                    }
                }).collect::<Vec<_>>()}
                <Show when=move || beats.with(Vec::is_empty)>
                    <tr><td colspan=cols>{move || t("No important events")}</td></tr>
                </Show>
            </tbody>
        </table>
    }
}

/// Page buttons. `page` is 1-based.
#[component]
pub fn Pager(
    page: RwSignal<usize>,
    #[prop(into)] total: Signal<usize>,
    #[prop(optional)] per_page: Option<usize>,
) -> impl IntoView {
    let per = per_page.unwrap_or(PER_PAGE).max(1);
    let pages = move || total.get().div_ceil(per).max(1);
    view! {
        <Show when=move || { pages() > 1 }>
            <nav class="pager">
                <button type="button" class="btn btn-sm btn-outline" title=move || t("Previous") disabled=move || page.get() <= 1
                    on:click=move |_| page.update(|p| *p = p.saturating_sub(1).max(1))>"‹"</button>
                <span>{move || format!("{} / {}", page.get(), pages())}</span>
                <button type="button" class="btn btn-sm btn-outline" title=move || t("Next") disabled=move || page.get() >= pages()
                    on:click=move |_| page.update(|p| *p += 1)>"›"</button>
            </nav>
        </Show>
    }
}
