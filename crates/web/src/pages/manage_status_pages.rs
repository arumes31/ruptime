//! Status page list (/manage-status-page) and create form (/add-status-page)
//! (upstream pages/ManageStatusPage.vue + AddStatusPage.vue). OWNER: web-admin agent.
use crate::api;
use crate::components::layout::Layout;
use crate::components::toast::toast_error;
use crate::i18n::t;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::A;
use leptos_router::hooks::use_location;
use ruptime_core::StatusPage;
use serde_json::json;

/// Slug rules shown on the form: a-z, 0-9 and "-", no "--".
pub fn valid_slug(s: &str) -> bool {
    !s.is_empty()
        && !s.contains("--")
        && s.chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

#[component]
pub fn ManageStatusPages() -> impl IntoView {
    let path = use_location().pathname;
    view! {
        <Layout>
            {move || if path.get() == "/add-status-page" { view! { <AddStatusPage/> }.into_any() } else { view! { <StatusPageList/> }.into_any() }}
        </Layout>
    }
}

#[component]
fn StatusPageList() -> impl IntoView {
    let pages = RwSignal::new(None::<Vec<StatusPage>>);
    spawn_local(async move {
        match api::get::<Vec<StatusPage>>("/api/status-pages").await {
            Ok(mut p) => {
                p.sort_by_key(|p| p.title.to_lowercase());
                pages.set(Some(p))
            }
            Err(e) => toast_error(e),
        }
    });
    view! {
        <div>
            <h1 class="mb-3">{move || t("Status Pages")}</h1>
            <div>
                <A href="/add-status-page" attr:class="btn btn-primary mb-3">"+ " {move || t("New Status Page")}</A>
            </div>
            <div class="shadow-box spl-list">
                {move || match pages.get() {
                    None => view! { <p class="p-3">"…"</p> }.into_any(),
                    Some(p) if p.is_empty() => view! { <div class="text-center p-3">{t("No status pages")}</div> }.into_any(),
                    Some(p) => p.into_iter().enumerate().map(|(i, sp)| {
                        let url = format!("/status/{}", sp.slug);
                        let icon = match sp.icon.clone().filter(|i| !i.is_empty()) {
                            Some(src) => view! { <img class="spl-icon" src=src alt=""/> }.into_any(),
                            None => {
                                let letter = sp.title.chars().next().unwrap_or('?').to_uppercase().to_string();
                                view! { <span class=format!("spl-icon spl-tint-{}", i % 3) aria-hidden="true">{letter}</span> }.into_any()
                            }
                        };
                        view! {
                            <div class="spl-row">
                                {icon}
                                <div class="spl-info">
                                    <a href=url.clone() class="spl-title">{sp.title.clone()}</a>
                                    <span class="spl-slug">{url.clone()}</span>
                                </div>
                                <div class="spl-actions">
                                    <a href=url class="btn btn-sm btn-normal">{t("Open")}</a>
                                    <a href=format!("/status/{}/edit", sp.slug) class="btn btn-sm btn-ghost">{t("Edit")}</a>
                                </div>
                            </div>
                        }
                    }).collect_view().into_any(),
                }}
            </div>
        </div>
    }
}

#[component]
fn AddStatusPage() -> impl IntoView {
    let title = RwSignal::new(String::new());
    let slug = RwSignal::new(String::new());
    let processing = RwSignal::new(false);
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let s = slug.get_untracked();
        if !valid_slug(&s) {
            toast_error(t("Accept characters:") + " a-z 0-9 - · " + &t("No consecutive dashes"));
            return;
        }
        processing.set(true);
        let body = json!({ "title": title.get_untracked(), "slug": s });
        spawn_local(async move {
            let res = api::post::<_, StatusPage>("/api/status-pages", &body).await;
            processing.set(false);
            match res {
                Ok(p) => {
                    if let Some(w) = web_sys::window() {
                        let _ = w.location().set_href(&format!("/status/{}/edit", p.slug));
                    }
                }
                Err(e) => toast_error(e),
            }
        });
    };
    view! {
        <div>
            <h1 class="mb-3">{move || t("Add New Status Page")}</h1>
            <form on:submit=submit>
                <div class="shadow-box p-4">
                    <div class="mb-3">
                        <label for="name" class="form-label">{move || t("Name")}</label>
                        <input id="name" class="form-control" required bind:value=title/>
                    </div>
                    <div class="mb-4">
                        <label for="slug" class="form-label">{move || t("Slug")}</label>
                        <div class="input-group">
                            <span class="input-group-text">"/status/"</span>
                            <input id="slug" class="form-control" autocapitalize="none" required bind:value=slug/>
                        </div>
                        <div class="form-text">
                            <ul>
                                <li>{move || t("Accept characters:")} " " <mark>"a-z"</mark> " " <mark>"0-9"</mark> " " <mark>"-"</mark></li>
                                <li>{move || t("No consecutive dashes")} " " <mark>"--"</mark></li>
                            </ul>
                        </div>
                    </div>
                    <button class="btn btn-primary w-100" type="submit" disabled=move || processing.get()>{move || t("Next")}</button>
                </div>
            </form>
        </div>
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn slugs() {
        assert!(super::valid_slug("my-page-1"));
        assert!(!super::valid_slug("My"));
        assert!(!super::valid_slug("a--b"));
        assert!(!super::valid_slug(""));
        assert!(!super::valid_slug("a b"));
    }
}
