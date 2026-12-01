//! Date/number formatting helpers shared by pages.
use chrono::{DateTime, Local, Utc};

/// "YYYY-MM-DD HH:MM:SS" in the browser's local time zone (upstream datetime format).
pub fn fmt_datetime(t: &DateTime<Utc>) -> String {
    t.with_timezone(&Local).format("%Y-%m-%d %H:%M:%S").to_string()
}

/// Ping in ms, rounded like upstream ("123 ms").
pub fn fmt_ping(p: Option<f64>) -> String {
    p.map(|p| format!("{} ms", p.round())).unwrap_or_else(|| "-".into())
}
