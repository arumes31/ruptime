//! Settings > Audit log: logins, settings changes, API keys, sessions and MCP changes, newest first.
use crate::api;
use crate::components::format::fmt_datetime;
use crate::components::toast::toast_error;
use crate::i18n::t;
use leptos::prelude::*;
use leptos::task::spawn_local;
use serde_json::Value;

const PAGE: usize = 100;

/// Label key of an action, e.g. "login.failed" -> "audit-login.failed"; unknown actions show as is.
fn action_label(action: &str) -> String {
    let key = format!("audit-{action}");
    let text = t(&key);
    if text == key {
        action.to_string()
    } else {
        text
    }
}

/// The details worth showing: changed setting names, key scopes, or the outcome of an MCP change.
fn details_text(d: &Value) -> String {
    let list = |v: &Value| {
        v.as_array().map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", ")
        })
    };
    if let Some(k) = list(&d["keys"]) {
        return k;
    }
    if let Some(s) = list(&d["scopes"]) {
        return s;
    }
    match d["ok"].as_bool() {
        Some(false) => t("failed"),
        _ => String::new(),
    }
}

#[component]
pub fn AuditLogSettings() -> impl IntoView {
    let entries = RwSignal::new(Vec::<Value>::new());
    let more = RwSignal::new(false);
    let load = move |before: Option<i64>| {
        spawn_local(async move {
            let url = match before {
                Some(id) => format!("/api/audit-log?limit={PAGE}&before={id}"),
                None => format!("/api/audit-log?limit={PAGE}"),
            };
            match api::get::<Value>(&url).await {
                Ok(v) => {
                    let page = v["entries"].as_array().cloned().unwrap_or_default();
                    more.set(page.len() == PAGE);
                    if before.is_some() {
                        entries.update(|e| e.extend(page));
                    } else {
                        entries.set(page);
                    }
                }
                Err(e) => toast_error(e),
            }
        })
    };
    load(None);
    let older = move |_| load(entries.with(|e| e.last().and_then(|x| x["id"].as_i64())));
    view! {
        <div class="my-4">
            <p class="small text-muted">{move || t("auditLogDescription")}</p>
            <p>{move || entries.with(Vec::is_empty).then(|| t("No entries"))}</p>
            <div class="table-responsive">
                <table class="table table-sm align-middle">
                    <thead>
                        <tr>
                            <th>{move || t("Time")}</th>
                            <th>{move || t("Who")}</th>
                            <th>{move || t("Action")}</th>
                            <th>{move || t("Details")}</th>
                        </tr>
                    </thead>
                    <tbody>
                        {move || entries.get().into_iter().map(|e| {
                            let time = e["time"].as_str()
                                .and_then(|s| s.parse::<chrono::DateTime<chrono::Utc>>().ok())
                                .map(|d| fmt_datetime(&d))
                                .unwrap_or_default();
                            let who = match e["ip"].as_str() {
                                Some(ip) => format!("{} ({ip})", e["actor"].as_str().unwrap_or_default()),
                                None => e["actor"].as_str().unwrap_or_default().to_string(),
                            };
                            let action = e["action"].as_str().unwrap_or_default().to_string();
                            let target = e["target"].as_str().unwrap_or_default().to_string();
                            let details = details_text(&e["details"]);
                            view! {
                                <tr>
                                    <td class="text-nowrap">{time}</td>
                                    <td>{who}</td>
                                    <td>{action_label(&action)} " " <span class="text-muted">{target}</span></td>
                                    <td class="small">{details}</td>
                                </tr>
                            }
                        }).collect_view()}
                    </tbody>
                </table>
            </div>
            <Show when=move || more.get()>
                <button class="btn btn-outline-secondary btn-sm" type="button" on:click=older>{move || t("Load older entries")}</button>
            </Show>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn details_show_keys_scopes_or_failure() {
        assert_eq!(super::details_text(&json!({"keys": ["a", "b"]})), "a, b");
        assert_eq!(
            super::details_text(&json!({"scopes": ["mcp_read"]})),
            "mcp_read"
        );
        assert_eq!(super::details_text(&json!({"ok": true})), "");
        assert_eq!(super::details_text(&json!({})), "");
    }
}
