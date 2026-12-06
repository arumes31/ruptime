//! Small helpers private to this crate (shared ones live in `ruptime_plugin::notify_util`).
use ruptime_plugin::NotifyContext;
use ruptime_plugin::notify_util::heartbeat_json;

#[cfg(test)]
thread_local! {
    /// Tests point fixed provider endpoints at the local mock server.
    pub static API_BASE: std::cell::RefCell<Option<String>> = const { std::cell::RefCell::new(None) };
}

/// A fixed provider endpoint. In tests the origin is replaced by the mock server's.
#[cfg(not(test))]
pub fn api(url: &str) -> String {
    url.to_string()
}

/// Test build: never reaches the real provider (unset base -> dead local port).
#[cfg(test)]
pub fn api(url: &str) -> String {
    let base = API_BASE
        .with(|b| b.borrow().clone())
        .unwrap_or_else(|| "http://127.0.0.1:9".into());
    let Ok(u) = url::Url::parse(url) else {
        return base;
    };
    let query = u.query().map(|q| format!("?{q}")).unwrap_or_default();
    format!("{base}{}{query}", u.path())
}

/// Upstream `baseURL + getMonitorRelativeURL(monitorJSON.id)`, when both are known.
pub fn monitor_url(ctx: &NotifyContext) -> Option<String> {
    let base = ctx.base_url.as_deref().filter(|b| !b.is_empty())?;
    let m = ctx.monitor.as_ref()?;
    Some(format!("{base}/dashboard/{}", m.id))
}

/// `heartbeatJSON["timezone"]` and `heartbeatJSON["localDateTime"]`, `None` for test sends.
pub fn local_time(ctx: &NotifyContext) -> Option<(String, String)> {
    let hb = heartbeat_json(ctx.heartbeat.as_ref()?, ctx);
    let s = |k: &str| {
        hb.get(k)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    Some((s("timezone"), s("localDateTime")))
}

/// Copy config values into a JSON payload under new names, skipping missing keys
/// (JavaScript drops `undefined` properties when serializing).
pub fn copy_keys(
    out: &mut ruptime_plugin::ruptime_core::JsonMap,
    config: &ruptime_plugin::ruptime_core::JsonMap,
    pairs: &[(&str, &str)],
) {
    for (to, from) in pairs {
        if let Some(v) = config.get(*from) {
            out.insert((*to).to_string(), v.clone());
        }
    }
}
