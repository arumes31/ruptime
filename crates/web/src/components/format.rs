//! Date/number formatting helpers shared by pages.
//!
//! Times are shown in the Display Timezone chosen in settings (localStorage `timezone`, "auto" = browser),
//! as upstream's datetime mixin does.
use std::cell::RefCell;

use chrono::{DateTime, Local, Utc};
use wasm_bindgen::{JsCast, JsValue};

thread_local! {
    // (time zone + locale, Intl formatter) of the last call; rebuilt when a setting changes.
    static FMT: RefCell<Option<(String, js_sys::Function)>> = const { RefCell::new(None) };
    static NUM: RefCell<Option<(String, js_sys::Function)>> = const { RefCell::new(None) };
}

/// Settings > General "Date and number format": `locale` formats in the UI language; anything else
/// keeps upstream's ISO style ("2026-12-11 14:03:22", "99.95%").
pub fn locale_formats() -> bool {
    crate::state::local_get("dateFormat").as_deref() == Some("locale")
}

/// `new Intl.<ctor>(locale, opts).format`, `None` when the browser refuses the arguments.
fn intl_format(ctor: &str, locale: &str, opts: &[(&str, JsValue)]) -> Option<js_sys::Function> {
    let o = js_sys::Object::new();
    for (k, v) in opts {
        js_sys::Reflect::set(&o, &(*k).into(), v).ok()?;
    }
    let intl = js_sys::Reflect::get(&js_sys::global(), &"Intl".into()).ok()?;
    let ctor: js_sys::Function = js_sys::Reflect::get(&intl, &ctor.into())
        .ok()?
        .dyn_into()
        .ok()?;
    let fmt = js_sys::Reflect::construct(&ctor, &js_sys::Array::of2(&locale.into(), &o)).ok()?;
    js_sys::Reflect::get(&fmt, &"format".into())
        .ok()?
        .dyn_into()
        .ok()
}

/// Display timezone from settings; None = browser local time.
pub fn display_timezone() -> Option<String> {
    crate::state::local_get("timezone").filter(|t| !t.is_empty() && t != "auto")
}

/// Date and time formatter: `sv-SE` gives "YYYY-MM-DD HH:MM:SS"; another locale gives its own style.
/// No `tz`: the browser's zone.
fn date_formatter(tz: Option<&str>, locale: &str) -> Option<js_sys::Function> {
    let mut opts: Vec<(&str, JsValue)> = vec![
        ("year", "numeric".into()),
        ("month", "2-digit".into()),
        ("day", "2-digit".into()),
        ("hour", "2-digit".into()),
        ("minute", "2-digit".into()),
        ("second", "2-digit".into()),
        ("hourCycle", "h23".into()),
    ];
    if let Some(tz) = tz {
        opts.push(("timeZone", tz.into()));
    }
    intl_format("DateTimeFormat", locale, &opts)
}

fn cached(
    cell: &'static std::thread::LocalKey<RefCell<Option<(String, js_sys::Function)>>>,
    key: String,
    make: impl FnOnce() -> Option<js_sys::Function>,
) -> Option<js_sys::Function> {
    cell.with(|c| {
        let mut c = c.borrow_mut();
        if c.as_ref().is_none_or(|(k, _)| *k != key) {
            *c = make().map(|f| (key, f));
        }
        c.as_ref().map(|(_, f)| f.clone())
    })
}

fn format_date(tz: Option<&str>, locale: &str, millis: i64) -> Option<String> {
    let key = format!("{}|{locale}", tz.unwrap_or_default());
    let f = cached(&FMT, key, || date_formatter(tz, locale))?;
    let date = js_sys::Date::new(&JsValue::from_f64(millis as f64));
    f.call1(&JsValue::NULL, &date).ok()?.as_string()
}

/// Date and time in the display timezone: upstream's "YYYY-MM-DD HH:MM:SS", or the UI language's
/// style when Settings > General asks for it.
pub fn fmt_datetime(t: &DateTime<Utc>) -> String {
    if locale_formats() {
        fmt_datetime_in(t, crate::i18n::locale())
    } else {
        fmt_iso(t)
    }
}

/// Always "YYYY-MM-DD HH:MM:SS" in the display timezone: for callers that cut the string apart.
pub fn fmt_iso(t: &DateTime<Utc>) -> String {
    fmt_datetime_in(t, "sv-SE".to_string())
}

fn fmt_datetime_in(t: &DateTime<Utc>, locale: String) -> String {
    let tz = display_timezone();
    if (tz.is_some() || locale != "sv-SE")
        && let Some(s) = format_date(tz.as_deref(), &locale, t.timestamp_millis())
    {
        return s;
    }
    t.with_timezone(&Local)
        .format("%Y-%m-%d %H:%M:%S")
        .to_string()
}

/// A 0..1 ratio as a percentage with up to two decimals, in the UI language's style; `None` in ISO mode.
pub fn fmt_percent(ratio: f64) -> Option<String> {
    if !locale_formats() {
        return None;
    }
    let locale = crate::i18n::locale();
    let f = cached(&NUM, locale.clone(), || {
        intl_format(
            "NumberFormat",
            &locale,
            &[
                ("style", "percent".into()),
                ("maximumFractionDigits", 2.into()),
            ],
        )
    })?;
    f.call1(&JsValue::NULL, &JsValue::from_f64(ratio))
        .ok()?
        .as_string()
}

/// Ping in ms, rounded like upstream ("123 ms").
pub fn fmt_ping(p: Option<f64>) -> String {
    p.map(|p| format!("{} ms", p.round()))
        .unwrap_or_else(|| "-".into())
}
