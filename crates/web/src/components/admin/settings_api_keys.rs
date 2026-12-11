//! Settings > API Keys (upstream components/settings/APIKeys.vue + APIKeyDialog.vue). OWNER: web-admin agent.
use super::common::{DATETIME_LOCAL, settings_ctx};
use crate::api;
use crate::components::confirm::confirm;
use crate::components::format::fmt_datetime;
use crate::components::icons::Icon;
use crate::components::modal::Modal;
use crate::components::toast::{toast_error, toast_result};
use crate::i18n::t;
use chrono::{NaiveDateTime, Utc};
use leptos::prelude::*;
use leptos::task::spawn_local;
use ruptime_core::ApiKey;

/// (scope, label key) in display order.
const SCOPES: [(&str, &str); 3] = [
    ("rest_read", "scopeRestRead"),
    ("mcp_read", "scopeMcpRead"),
    ("mcp_write", "scopeMcpWrite"),
];

/// Days left when the key expires within two weeks (and has not yet).
fn expires_soon(k: &ApiKey) -> Option<i64> {
    let left = k.expires? - Utc::now();
    (left > chrono::Duration::zero() && left <= chrono::Duration::days(14)).then(|| left.num_days())
}

fn key_status(k: &ApiKey) -> (&'static str, &'static str) {
    if k.expires.is_some_and(|e| e <= Utc::now()) {
        ("bg-danger", "apiKey-expired")
    } else if k.active {
        ("bg-primary", "apiKey-active")
    } else {
        ("bg-secondary", "apiKey-inactive")
    }
}

#[component]
pub fn ApiKeysSettings() -> impl IntoView {
    let ctx = settings_ctx();
    let keys = RwSignal::new(Vec::<ApiKey>::new());
    let load = move || {
        spawn_local(async move {
            match api::get::<Vec<ApiKey>>("/api/api-keys").await {
                Ok(k) => keys.set(k),
                Err(e) => toast_error(e),
            }
        })
    };
    load();
    let open = RwSignal::new(false);
    let name = RwSignal::new(String::new());
    let expires = RwSignal::new(String::new());
    let never = RwSignal::new(false);
    let created = RwSignal::new(None::<String>);
    let scopes = RwSignal::new(vec!["rest_read".to_string(), "mcp_read".to_string()]);
    let show = move |_| {
        name.set(String::new());
        scopes.set(vec!["rest_read".into(), "mcp_read".into()]);
        expires.set(
            (chrono::Local::now() + chrono::Duration::days(90))
                .format(DATETIME_LOCAL)
                .to_string(),
        );
        never.set(false);
        created.set(None);
        open.set(true);
    };
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let exp = if never.get_untracked() {
            None
        } else {
            // datetime-local is the browser's wall time.
            match NaiveDateTime::parse_from_str(&expires.get_untracked(), DATETIME_LOCAL) {
                Ok(w) => w
                    .and_local_timezone(chrono::Local)
                    .earliest()
                    .map(|d| d.with_timezone(&Utc)),
                Err(_) => {
                    toast_error(t("Invalid expiry date"));
                    return;
                }
            }
        };
        let chosen = scopes.get_untracked();
        if chosen.is_empty() {
            toast_error(t("Choose at least one permission"));
            return;
        }
        let body = ApiKey {
            name: name.get_untracked(),
            expires: exp,
            active: true,
            scopes: chosen,
            ..Default::default()
        };
        spawn_local(async move {
            match api::post::<_, ApiKey>("/api/api-keys", &body).await {
                Ok(k) => {
                    created.set(k.key);
                    load();
                }
                Err(e) => toast_error(e),
            }
        });
    };
    let action = move |id: i64, what: &'static str| {
        spawn_local(async move {
            if what == "disable" && !confirm(t("disableAPIKeyMsg")).await {
                return;
            }
            if what == "delete" && !confirm(t("deleteAPIKeyMsg")).await {
                return;
            }
            let res = if what == "delete" {
                api::delete(&format!("/api/api-keys/{id}")).await
            } else {
                api::post::<_, ()>(&format!("/api/api-keys/{id}/{what}"), &()).await
            };
            let _ = toast_result(res, &t("Saved."));
            load();
        });
    };
    view! {
        <div class="my-4">
            <Show when=move || ctx.bool("disableAuth")>
                <div class="text-center mt-3">{move || t("Authentication is disabled. API keys still protect /metrics.")}</div>
            </Show>
            <div class="mb-3">
                <button class="btn btn-primary" type="button" on:click=show>{move || t("Add API Key")}</button>
            </div>
            <p>{move || keys.with(Vec::is_empty).then(|| t("No API Keys"))}</p>
            {move || {
                let soon: Vec<String> = keys.with(|ks| ks.iter().filter(|k| k.active).filter_map(|k| {
                    expires_soon(k).map(|d| t("apiKeyExpiresSoon").replace("{name}", &k.name).replace("{days}", &d.to_string()))
                }).collect());
                (!soon.is_empty()).then(|| view! {
                    <div class="alert alert-warning" role="alert">
                        {soon.into_iter().map(|m| view! { <div>{m}</div> }).collect_view()}
                    </div>
                })
            }}
            <ul class="list-group mb-3">
                {move || keys.get().into_iter().map(|k| {
                    let (cls, label) = key_status(&k);
                    let id = k.id;
                    view! {
                        <li class="list-group-item d-flex justify-content-between align-items-center flex-wrap gap-2">
                            <div>
                                <span class=format!("badge {cls} me-2")>{t(label)}</span>
                                <strong>{format!("uk{id}_****** {}", k.name)}</strong>
                                <span class="ms-2">
                                    {SCOPES.iter().filter(|(s, _)| k.scopes.iter().any(|x| x == s)).map(|(_, label)| view! {
                                        <span class="badge bg-light text-dark me-1">{t(label)}</span>
                                    }).collect_view()}
                                </span>
                                <div class="small text-muted">
                                    {t("createdAt").replace("{date}", &k.created_date.map(|d| fmt_datetime(&d)).unwrap_or_default())}
                                    " · "
                                    {format!("{}: {}", t("Expires"), k.expires.map(|d| fmt_datetime(&d)).unwrap_or_else(|| t("Never")))}
                                </div>
                            </div>
                            <div class="d-flex gap-2">
                                {if k.active {
                                    view! { <button class="btn btn-sm btn-outline-secondary" type="button" on:click=move |_| action(id, "disable")>{move || t("Disable")}</button> }.into_any()
                                } else {
                                    view! { <button class="btn btn-sm btn-outline-primary" type="button" on:click=move |_| action(id, "enable")>{move || t("Enable")}</button> }.into_any()
                                }}
                                <button class="btn btn-sm btn-outline-danger" type="button" on:click=move |_| action(id, "delete")>{move || t("Delete")}</button>
                            </div>
                        </li>
                    }
                }).collect_view()}
            </ul>
            // The keys serve the REST API (General > API) and the MCP server (Settings > MCP); linked here next to them.
            <div class="text-center mt-3 small">
                {move || t("restApiDescription")}<br/>
                {move || t("apiDocumentation")} ": "
                <a href="/api/docs" target="_blank" rel="noopener">"/api/docs"</a>
                " · MCP: " <code>"/mcp"</code>
            </div>
            <Modal show=open title=Signal::derive(|| t("Add API Key"))>
                <Show when=move || created.with(Option::is_none) fallback=move || view! {
                    <p>{move || t("Please note this API Key as it will not be shown again.")}</p>
                    <div class="input-group mb-3">
                        <input class="form-control" readonly prop:value=move || created.get().unwrap_or_default()/>
                        <button class="btn btn-outline-primary" type="button" title=move || t("Copy") on:click=move |_| {
                            if let (Some(w), Some(k)) = (web_sys::window(), created.get_untracked()) {
                                let _ = w.navigator().clipboard().write_text(&k);
                            }
                        }><Icon name="copy"/></button>
                    </div>
                    <button class="btn btn-primary" type="button" on:click=move |_| open.set(false)>{move || t("Continue")}</button>
                }>
                    <form on:submit=submit>
                        <div class="mb-3">
                            <label for="key-name" class="form-label">{move || t("Key Name")}</label>
                            <input id="key-name" class="form-control" required bind:value=name/>
                        </div>
                        <div class="mb-3">
                            <label for="expires" class="form-label">{move || t("Expiry date")}</label>
                            <input id="expires" type="datetime-local" class="form-control" required=move || !never.get()
                                disabled=move || never.get() bind:value=expires/>
                        </div>
                        <div class="mb-3 form-check">
                            <input id="never-expires" type="checkbox" class="form-check-input" bind:checked=never/>
                            <label for="never-expires" class="form-check-label">{move || t("Don't expire")}</label>
                        </div>
                        <fieldset class="mb-3">
                            <legend class="form-label fs-6">{move || t("Permissions")}</legend>
                            {SCOPES.iter().map(|(scope, label)| {
                                let scope = scope.to_string();
                                let id = format!("scope-{scope}");
                                let s2 = scope.clone();
                                view! {
                                    <div class="form-check">
                                        <input id=id.clone() type="checkbox" class="form-check-input"
                                            prop:checked=move || scopes.with(|v| v.contains(&scope))
                                            on:change=move |ev| {
                                                let on = event_target_checked(&ev);
                                                scopes.update(|v| {
                                                    v.retain(|x| x != &s2);
                                                    if on { v.push(s2.clone()); }
                                                });
                                            }/>
                                        <label for=id class="form-check-label">{move || t(label)}</label>
                                    </div>
                                }
                            }).collect_view()}
                            <div class="form-text">{move || t("scopeMcpWriteHint")}</div>
                        </fieldset>
                        <button type="submit" class="btn btn-primary">{move || t("Generate")}</button>
                    </form>
                </Show>
            </Modal>
        </div>
    }
}
