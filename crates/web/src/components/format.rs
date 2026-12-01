//! Date/number formatting helpers shared by pages.
//!
//! Times are shown in the Display Timezone chosen in settings (localStorage `timezone`, "auto" = browser),
//! as upstream's datetime mixin does.
use std::cell::RefCell;

use chrono::{DateTime, Local, Utc};
use wasm_bindgen::{JsCast, JsValue};

thread_local! {
    // (time zone, Intl formatter) of the last call; rebuilt when the setting changes.
    static FMT: RefCell<Option<(String, js_sys::Function)>> = const { RefCell::new(None) };
}

/// Display timezone from settings; None = browser local time.
pub fn display_timezone() -> Option<String> {
    crate::state::local_get("timezone").filter(|t| !t.is_empty() && t != "auto")
}

/// `Intl.DateTimeFormat("sv-SE", {timeZone})` formats as "YYYY-MM-DD HH:MM:SS". Built through
/// `Reflect::construct` so an invalid zone name is an `Err` (falls back to local time), not a panic.
fn intl_formatter(tz: &str) -> Option<js_sys::Function> {
    let opts = js_sys::Object::new();
    for (k, v) in [
        ("timeZone", tz),
        ("year", "numeric"),
        ("month", "2-digit"),
        ("day", "2-digit"),
        ("hour", "2-digit"),
        ("minute", "2-digit"),
        ("second", "2-digit"),
        ("hourCycle", "h23"),
    ] {
        js_sys::Reflect::set(&opts, &k.into(), &v.into()).ok()?;
    }
    let intl = js_sys::Reflect::get(&js_sys::global(), &"Intl".into()).ok()?;
    let ctor: js_sys::Function = js_sys::Reflect::get(&intl, &"DateTimeFormat".into())
        .ok()?
        .dyn_into()
        .ok()?;
    let fmt =
        js_sys::Reflect::construct(&ctor, &js_sys::Array::of2(&"sv-SE".into(), &opts)).ok()?;
    js_sys::Reflect::get(&fmt, &"format".into())
        .ok()?
        .dyn_into()
        .ok()
}

fn format_in_tz(tz: &str, millis: i64) -> Option<String> {
    let f = FMT.with(|c| {
        let mut c = c.borrow_mut();
        if c.as_ref().is_none_or(|(z, _)| z != tz) {
            *c = intl_formatter(tz).map(|f| (tz.to_string(), f));
        }
        c.as_ref().map(|(_, f)| f.clone())
    })?;
    let date = js_sys::Date::new(&JsValue::from_f64(millis as f64));
    f.call1(&JsValue::NULL, &date).ok()?.as_string()
}

/// "YYYY-MM-DD HH:MM:SS" in the display timezone (upstream datetime format).
pub fn fmt_datetime(t: &DateTime<Utc>) -> String {
    display_timezone()
        .and_then(|tz| format_in_tz(&tz, t.timestamp_millis()))
        .unwrap_or_else(|| {
            t.with_timezone(&Local)
                .format("%Y-%m-%d %H:%M:%S")
                .to_string()
        })
}

/// Ping in ms, rounded like upstream ("123 ms").
pub fn fmt_ping(p: Option<f64>) -> String {
    p.map(|p| format!("{} ms", p.round()))
        .unwrap_or_else(|| "-".into())
}
