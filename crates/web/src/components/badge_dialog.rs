//! Badge link generator (upstream components/BadgeLinkGeneratorDialog.vue).
//!
//! ```ignore
//! <BadgeDialog show=open monitor_id=id name=monitor_name/>
//! ```
use std::collections::BTreeMap;

use leptos::prelude::*;

use super::icons::Icon;
use super::modal::Modal;
use crate::i18n::{t, tf};
use crate::state;

/// Badge types and the URL parameters each one takes, in upstream's order.
const TYPES: &[(&str, &[&str])] = &[
    (
        "status",
        &["upColor", "downColor", "pendingColor", "maintenanceColor"],
    ),
    ("uptime", VALUE_PARAMS),
    ("ping", VALUE_PARAMS),
    ("avg-response", VALUE_PARAMS),
    (
        "cert-exp",
        &[
            "labelPrefix",
            "labelSuffix",
            "prefix",
            "suffix",
            "upColor",
            "warnColor",
            "downColor",
            "warnDays",
            "downDays",
            "labelColor",
        ],
    ),
    (
        "response",
        &[
            "labelPrefix",
            "labelSuffix",
            "prefix",
            "suffix",
            "color",
            "labelColor",
        ],
    ),
];
const VALUE_PARAMS: &[&str] = &[
    "duration",
    "labelPrefix",
    "labelSuffix",
    "prefix",
    "suffix",
    "color",
    "labelColor",
];
const STYLES: &[&str] = &["plastic", "flat", "flat-square", "for-the-badge", "social"];

/// Inputs in upstream's order: (parameter, label key, placeholder, input type). "label" and "value" apply to
/// every badge type.
const FIELDS: &[(&str, &str, &str, &str)] = &[
    ("duration", "Badge Duration (in hours)", "24", "number"),
    ("label", "Badge Label", "", "text"),
    ("prefix", "Badge Prefix", "", "text"),
    ("suffix", "Badge Suffix", "%", "text"),
    ("labelColor", "Badge Label Color", "#555", "text"),
    ("color", "Badge Color", "#66c20a", "text"),
    ("labelPrefix", "Badge Label Prefix", "", "text"),
    ("labelSuffix", "Badge Label Suffix", "h", "text"),
    ("upColor", "Badge Up Color", "#66c20a", "text"),
    ("downColor", "Badge Down Color", "#c2290a", "text"),
    ("pendingColor", "Badge Pending Color", "#f8a306", "text"),
    (
        "maintenanceColor",
        "Badge Maintenance Color",
        "#1747f5",
        "text",
    ),
    ("warnColor", "Badge Warn Color", "#1747f5", "text"),
    ("warnDays", "Badge Warn Days", "14", "number"),
    ("downDays", "Badge Down Days", "7", "number"),
];

fn params(kind: &str) -> &'static [&'static str] {
    TYPES
        .iter()
        .find(|(k, _)| *k == kind)
        .map(|(_, p)| *p)
        .unwrap_or_default()
}

/// `application/x-www-form-urlencoded` value, as `URLSearchParams` writes it.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                char::from(b).to_string()
            }
            b' ' => "+".into(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// `scheme://host[:port]` of a URL.
fn origin(url: &str) -> &str {
    let start = url.find("://").map_or(0, |i| i + 3);
    url[start..]
        .find('/')
        .map_or(url, |end| &url[..start + end])
}

/// Upstream `badgeURL`: only parameters of the chosen type are used, the duration is a path segment, and the
/// default style is left out.
pub fn badge_url(
    base: &str,
    monitor_id: i64,
    kind: &str,
    style: &str,
    values: &BTreeMap<&'static str, String>,
) -> String {
    let set = |p: &str| values.get(p).filter(|v| !v.is_empty());
    let mut url = format!("{}/api/badge/{monitor_id}/{kind}", origin(base));
    let mut query = vec![];
    for p in params(kind) {
        match set(p) {
            Some(d) if *p == "duration" => url.push_str(&format!("/{}", encode(d))),
            Some(v) => query.push(format!("{p}={}", encode(v))),
            None => {}
        }
    }
    if let Some(v) = set("label") {
        query.push(format!("label={}", encode(v)));
    }
    if style != "flat" && !style.is_empty() {
        query.push(format!("style={}", encode(style)));
    }
    if let Some(v) = set("value") {
        query.push(format!("value={}", encode(v)));
    }
    if !query.is_empty() {
        url.push('?');
        url.push_str(&query.join("&"));
    }
    url
}

#[component]
pub fn BadgeDialog(
    show: RwSignal<bool>,
    monitor_id: i64,
    #[prop(into)] name: String,
) -> impl IntoView {
    let kind = RwSignal::new("status".to_string());
    let style = RwSignal::new("flat".to_string());
    let values = RwSignal::new(BTreeMap::<&'static str, String>::new());
    let url = Memo::new(move |_| {
        badge_url(
            &state::base_url(),
            monitor_id,
            &kind.get(),
            &style.get(),
            &values.get(),
        )
    });
    let input = move |param: &'static str,
                      label: &'static str,
                      placeholder: &'static str,
                      ty: &'static str| {
        let id = format!("badge-{param}");
        view! {
            <div class="mb-3">
                <label class="form-label" for=id.clone()>{move || t(label)}</label>
                <input id=id type=ty min="0" class="form-control" placeholder=placeholder
                    prop:value=move || values.with(|v| v.get(param).cloned().unwrap_or_default())
                    on:input=move |e| values.update(|v| { v.insert(param, event_target_value(&e)); })/>
            </div>
        }
    };
    let select = move |id: &'static str,
                       label: &'static str,
                       options: Vec<&'static str>,
                       value: RwSignal<String>| {
        view! {
            <div class="mb-3">
                <label class="form-label" for=id>{move || t(label)}</label>
                <select id=id class="form-select" on:change=move |e| value.set(event_target_value(&e))>
                    {options.into_iter().map(|o| view! {
                        <option value=o selected=move || value.with(|v| v == o)>{o}</option>
                    }).collect::<Vec<_>>()}
                </select>
            </div>
        }
    };
    let title = Signal::derive(move || tf("Badge Link Generator", &[&name]));
    view! {
        <Modal show=show title=title>
            <p class="form-text mb-3">
                {move || {
                    let text = t("Badge Link Generator Helptext");
                    let (before, after) = text.split_once("{documentation}").unwrap_or((&text, ""));
                    view! {
                        {before.to_string()}
                        <a href="https://github.com/louislam/uptime-kuma/wiki/Badge" target="_blank" rel="noopener noreferrer">{t("documentation")}</a>
                        {after.to_string()}
                    }
                }}
            </p>
            {select("badge-type", "Badge Type", TYPES.iter().map(|(k, _)| *k).collect(), kind)}
            {move || {
                let shown = params(&kind.get());
                FIELDS.iter()
                    .filter(|(p, ..)| *p == "label" || shown.contains(p))
                    .map(|(p, label, placeholder, ty)| input(p, label, placeholder, ty))
                    .collect::<Vec<_>>()
            }}
            {select("badge-style", "Badge Style", STYLES.to_vec(), style)}
            {input("value", "Badge value (For Testing only.)", "", "text")}
            <div class="mb-3 text-center">
                <img src=move || url.get() alt=move || t("Badge Preview")/>
            </div>
            <div class="mb-3">
                <label class="form-label" for="badge-url">{move || t("Badge URL")}</label>
                <div class="input-group">
                    <input id="badge-url" type="url" class="form-control" readonly prop:value=move || url.get()/>
                    <button type="button" class="btn btn-outline" title=move || t("Copy to Clipboard")
                        on:click=move |_| state::copy_text(&url.get_untracked())><Icon name="copy"/></button>
                </div>
            </div>
        </Modal>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_like_upstream() {
        let mut v = BTreeMap::new();
        assert_eq!(
            badge_url("https://up.example.com/sub/", 7, "status", "flat", &v),
            "https://up.example.com/api/badge/7/status"
        );
        v.insert("duration", "720".to_string());
        v.insert("suffix", " %".to_string());
        v.insert("label", "My API".to_string());
        v.insert("upColor", "#0f0".to_string());
        // upColor is not an uptime parameter; the duration becomes a path segment.
        assert_eq!(
            badge_url("http://localhost:3001", 7, "uptime", "social", &v),
            "http://localhost:3001/api/badge/7/uptime/720?suffix=+%25&label=My+API&style=social"
        );
        assert_eq!(
            badge_url("http://h", 1, "status", "flat", &v),
            "http://h/api/badge/1/status?upColor=%230f0&label=My+API"
        );
    }
}
