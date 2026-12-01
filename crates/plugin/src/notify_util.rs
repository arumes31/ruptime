//! Shared helpers for notification providers. OWNER: notify-a agent.
//! Port of upstream server/notification-providers/notification-provider.js helpers.

use kuma_core::Monitor;

/// Upstream `extractAddress`: the human-readable target of a monitor.
pub fn extract_address(monitor: Option<&Monitor>) -> String {
    let Some(m) = monitor else { return String::new() };
    let host = m.hostname.clone().unwrap_or_default();
    match m.kind.as_str() {
        "push" => "Heartbeat".into(),
        "ping" | "dns" => host,
        "port" | "gamedig" | "steam" => match m.port {
            Some(p) if p != 0 => format!("{host}:{p}"),
            _ => host,
        },
        "globalping" => match m.config.get("subtype").and_then(|v| v.as_str()) {
            Some("ping") | Some("dns") => host,
            Some("http") => m.url.clone().unwrap_or_default(),
            _ => String::new(),
        },
        _ => match m.url.as_deref() {
            Some(u) if !["https://", "http://", ""].contains(&u) => u.to_string(),
            _ => String::new(),
        },
    }
}

/// Upstream `renderTemplate` (LiquidJS). STUB until notify-a ports it with the `liquid` crate.
pub fn render_template(template: &str, _ctx: &crate::NotifyContext) -> anyhow::Result<String> {
    // STUB
    Ok(template.to_string())
}
