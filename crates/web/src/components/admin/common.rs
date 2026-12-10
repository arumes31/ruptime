//! Helpers shared by the admin pages: browser glue (timezones, dates, dialogs), small widgets and the pure logic
//! that the pages test. OWNER: web-admin agent.
use crate::components::toast::{toast_error, toast_result};
use chrono::{DateTime, NaiveDate, NaiveDateTime, Utc};
use leptos::prelude::*;
use ruptime_core::{JsonMap, Status};
use serde_json::Value;
use wasm_bindgen::{JsCast, JsValue};

// ---------- browser glue ----------
fn intl() -> Option<js_sys::Object> {
    js_sys::Reflect::get(&js_sys::global(), &"Intl".into())
        .ok()?
        .dyn_into()
        .ok()
}

/// IANA zones the browser knows (`Intl.supportedValuesOf("timeZone")`).
pub fn timezone_list() -> Vec<String> {
    let Some(intl) = intl() else { return vec![] };
    let Ok(f) = js_sys::Reflect::get(&intl, &"supportedValuesOf".into())
        .and_then(|f| f.dyn_into::<js_sys::Function>())
    else {
        return vec![];
    };
    match f
        .call1(&intl, &"timeZone".into())
        .map(|v| js_sys::Array::from(&v))
    {
        Ok(a) => a.iter().filter_map(|v| v.as_string()).collect(),
        Err(_) => vec![],
    }
}

/// The browser's own zone.
pub fn guess_timezone() -> String {
    let dtf = js_sys::Intl::DateTimeFormat::new(&js_sys::Array::new(), &js_sys::Object::new());
    js_sys::Reflect::get(&dtf.resolved_options(), &"timeZone".into())
        .ok()
        .and_then(|v| v.as_string())
        .unwrap_or_else(|| "UTC".into())
}

/// Offset of `tz` from UTC at the instant `utc_ms`, in ms. Unknown zones count as UTC.
pub fn tz_offset_ms(tz: &str, utc_ms: i64) -> i64 {
    let opts = js_sys::Object::new();
    for (k, v) in [
        ("timeZone", tz),
        ("hourCycle", "h23"),
        ("year", "numeric"),
        ("month", "2-digit"),
        ("day", "2-digit"),
        ("hour", "2-digit"),
        ("minute", "2-digit"),
        ("second", "2-digit"),
    ] {
        let _ = js_sys::Reflect::set(&opts, &k.into(), &v.into());
    }
    let dtf = js_sys::Intl::DateTimeFormat::new(&js_sys::Array::of1(&"en-US".into()), &opts);
    let date = js_sys::Date::new(&JsValue::from_f64(utc_ms as f64));
    let mut p = [0i64; 6];
    for part in dtf.format_to_parts(&date).iter() {
        let get = |k: &str| {
            js_sys::Reflect::get(&part, &k.into())
                .ok()
                .and_then(|v| v.as_string())
        };
        let idx = match get("type").as_deref() {
            Some("year") => 0,
            Some("month") => 1,
            Some("day") => 2,
            Some("hour") => 3,
            Some("minute") => 4,
            Some("second") => 5,
            _ => continue,
        };
        p[idx] = get("value").and_then(|v| v.parse().ok()).unwrap_or(0);
    }
    let wall = NaiveDate::from_ymd_opt(p[0] as i32, p[1] as u32, p[2] as u32)
        .and_then(|d| d.and_hms_opt(p[3] as u32, p[4] as u32, p[5] as u32));
    match wall {
        Some(w) => w.and_utc().timestamp_millis() - utc_ms.div_euclid(1000) * 1000,
        None => 0,
    }
}

/// Wall-clock time in a zone -> UTC instant, given the zone's offset function (ms at a UTC instant).
pub fn wall_to_utc(wall: NaiveDateTime, offset: impl Fn(i64) -> i64) -> Option<DateTime<Utc>> {
    let guess = wall.and_utc().timestamp_millis();
    let first = guess - offset(guess);
    // Second pass corrects guesses that landed on the other side of a DST switch.
    let utc = guess - offset(first);
    DateTime::from_timestamp_millis(utc)
}

pub fn utc_to_wall(t: DateTime<Utc>, offset: impl Fn(i64) -> i64) -> NaiveDateTime {
    let ms = t.timestamp_millis();
    DateTime::from_timestamp_millis(ms + offset(ms))
        .map(|d| d.naive_utc())
        .unwrap_or_else(|| t.naive_utc())
}

/// `<input type=datetime-local>` value format.
pub const DATETIME_LOCAL: &str = "%Y-%m-%dT%H:%M";

/// Reads a picked file as a `data:` URL.
pub async fn read_file_data_url(file: web_sys::File) -> Result<String, String> {
    let reader = web_sys::FileReader::new().map_err(|_| crate::i18n::t("Cannot read file"))?;
    let (tx, rx) = futures::channel::oneshot::channel::<()>();
    let tx = std::cell::RefCell::new(Some(tx));
    let onload = wasm_bindgen::closure::Closure::<dyn FnMut()>::new(move || {
        if let Some(tx) = tx.borrow_mut().take() {
            let _ = tx.send(());
        }
    });
    reader.set_onloadend(Some(onload.as_ref().unchecked_ref()));
    reader
        .read_as_data_url(&file)
        .map_err(|_| crate::i18n::t("Cannot read file"))?;
    rx.await.map_err(|_| crate::i18n::t("Cannot read file"))?;
    drop(onload);
    reader
        .result()
        .ok()
        .and_then(|v| v.as_string())
        .ok_or_else(|| crate::i18n::t("Cannot read file"))
}

pub fn js_call(obj: &JsValue, method: &str, args: &[JsValue]) -> Result<JsValue, String> {
    let f: js_sys::Function = js_sys::Reflect::get(obj, &method.into())
        .ok()
        .and_then(|f| f.dyn_into().ok())
        .ok_or_else(|| crate::i18n::tf("{0} is not supported by this browser", &[method]))?;
    f.apply(obj, &args.iter().collect::<js_sys::Array>())
        .map_err(|e| format!("{e:?}"))
}

async fn js_await(v: JsValue) -> Result<JsValue, String> {
    wasm_bindgen_futures::JsFuture::from(js_sys::Promise::from(v))
        .await
        .map_err(|e| {
            js_sys::Reflect::get(&e, &"message".into())
                .ok()
                .and_then(|m| m.as_string())
                .unwrap_or_else(|| format!("{e:?}"))
        })
}

/// base64url (VAPID key) -> bytes.
pub fn b64url_decode(s: &str) -> Option<Vec<u8>> {
    const A: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in s.trim_end_matches('=').bytes() {
        let c = match c {
            b'+' => b'-',
            b'/' => b'_',
            c => c,
        };
        acc = (acc << 6) | A.iter().position(|a| *a == c)? as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Registers /sw.js and subscribes this browser to Web Push; returns the PushSubscription JSON.
pub async fn webpush_subscribe() -> Result<Value, String> {
    let key = crate::api::get::<Value>("/api/webpush/vapid-public-key").await?;
    let key = key
        .get("key")
        .and_then(Value::as_str)
        .and_then(b64url_decode)
        .ok_or_else(|| crate::i18n::t("Invalid VAPID public key"))?;
    let unsupported = || crate::i18n::t("Service workers are not supported (HTTPS is required)");
    let nav: JsValue = web_sys::window()
        .ok_or_else(unsupported)?
        .navigator()
        .into();
    let sw = js_sys::Reflect::get(&nav, &"serviceWorker".into()).map_err(|_| unsupported())?;
    if sw.is_undefined() {
        return Err(unsupported());
    }
    js_await(js_call(&sw, "register", &["/sw.js".into()])?).await?;
    let reg =
        js_await(js_sys::Reflect::get(&sw, &"ready".into()).map_err(|_| unsupported())?).await?;
    let pm = js_sys::Reflect::get(&reg, &"pushManager".into()).map_err(|_| unsupported())?;
    let opts = js_sys::Object::new();
    let _ = js_sys::Reflect::set(&opts, &"userVisibleOnly".into(), &true.into());
    let _ = js_sys::Reflect::set(
        &opts,
        &"applicationServerKey".into(),
        &js_sys::Uint8Array::from(key.as_slice()).into(),
    );
    let sub = js_await(js_call(&pm, "subscribe", &[opts.into()])?).await?;
    let json = js_sys::JSON::stringify(&sub).map_err(|_| unsupported())?;
    serde_json::from_str(&String::from(json)).map_err(|e| e.to_string())
}

/// First file of an `<input type=file>` change event.
pub fn event_file(ev: &leptos::ev::Event) -> Option<web_sys::File> {
    let input: web_sys::HtmlInputElement = ev.target()?.dyn_into().ok()?;
    input.files()?.get(0)
}

// ---------- settings ----------

/// Server settings shared by the Settings sub-pages (provided by the Settings page).
#[derive(Clone, Copy)]
pub struct SettingsCtx {
    pub settings: RwSignal<JsonMap>,
    pub loaded: RwSignal<bool>,
}

impl SettingsCtx {
    pub fn new() -> Self {
        let ctx = SettingsCtx {
            settings: RwSignal::new(JsonMap::new()),
            loaded: RwSignal::new(false),
        };
        ctx.load();
        ctx
    }

    pub fn load(self) {
        leptos::task::spawn_local(async move {
            match crate::api::get::<JsonMap>("/api/settings").await {
                Ok(mut s) => {
                    apply_settings_defaults(&mut s);
                    crate::state::app().settings.set(s.clone());
                    self.settings.set(s);
                    self.loaded.set(true);
                }
                Err(e) => toast_error(e),
            }
        });
    }

    /// PUT /api/settings; `current_password` is needed when `disableAuth` changes.
    pub fn save(self, current_password: Option<String>, then: impl FnOnce(bool) + 'static) {
        if self.settings.with_untracked(|s| {
            s.get("keepDataPeriodDays")
                .and_then(Value::as_i64)
                .unwrap_or(0)
        }) < 0
        {
            toast_error(crate::i18n::t("dataRetentionTimeError"));
            return;
        }
        let body = serde_json::json!({ "settings": self.settings.get_untracked(), "current_password": current_password });
        leptos::task::spawn_local(async move {
            let res = crate::api::put::<_, ()>("/api/settings", &body).await;
            let res = toast_result(res, &crate::i18n::t("Saved."));
            self.load();
            then(res.is_ok());
        });
    }

    pub fn get(self, key: &'static str) -> Value {
        self.settings
            .with(|s| s.get(key).cloned().unwrap_or(Value::Null))
    }

    pub fn str(self, key: &'static str) -> String {
        self.get(key).as_str().unwrap_or_default().to_string()
    }

    pub fn bool(self, key: &'static str) -> bool {
        self.get(key).as_bool().unwrap_or(false)
    }

    pub fn set(self, key: &'static str, v: impl Into<Value>) {
        let v = v.into();
        self.settings.update(|s| {
            s.insert(key.into(), v);
        });
    }
}

pub fn settings_ctx() -> SettingsCtx {
    use_context::<SettingsCtx>().unwrap_or_else(SettingsCtx::new)
}

// ---------- widgets ----------

/// `<option>`s marked `selected` from `current`: a select's value property is applied before its options exist,
/// so `prop:value` alone does not show the initial value.
pub fn options(list: Vec<(String, String)>, current: Signal<String>) -> impl IntoView {
    list.into_iter()
        .map(|(v, label)| {
            let v2 = v.clone();
            view! { <option value=v selected=move || current.with(|c| *c == v2)>{label}</option> }
        })
        .collect_view()
}

/// Static (value, i18n key) pairs for `options`.
pub fn static_options(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(v, k)| ((*v).to_string(), crate::i18n::t(k)))
        .collect()
}

/// Selected ids of a checkbox list; toggles membership.
pub fn toggle_id(list: RwSignal<Vec<i64>>, id: i64, on: bool) {
    list.update(|l| {
        l.retain(|x| *x != id);
        if on {
            l.push(id);
        }
    });
}

/// Searchable checkbox picker over `(id, label)` options.
#[component]
pub fn MultiPicker(
    #[prop(into)] options: Signal<Vec<(i64, String)>>,
    selected: RwSignal<Vec<i64>>,
    #[prop(into)] placeholder: String,
) -> impl IntoView {
    let filter = RwSignal::new(String::new());
    let all_selected = move || {
        let n = options.with(|o| o.len());
        n > 0 && selected.with(|s| s.len()) == n
    };
    view! {
        <div class="multi-picker">
            <input class="form-control mb-2" placeholder=placeholder bind:value=filter/>
            <label class="form-check">
                <input type="checkbox" class="form-check-input" prop:checked=all_selected
                    on:change=move |ev| {
                        let ids = if event_target_checked(&ev) { options.with(|o| o.iter().map(|(id, _)| *id).collect()) } else { vec![] };
                        selected.set(ids)
                    }/>
                {move || crate::i18n::t(if all_selected() { "Deselect All" } else { "Select All" })}
            </label>
            <div class="multi-picker-list">
                {move || {
                    let f = filter.get().to_lowercase();
                    options.get().into_iter().filter(|(_, l)| l.to_lowercase().contains(&f)).map(|(id, label)| view! {
                        <label class="form-check">
                            <input type="checkbox" class="form-check-input"
                                prop:checked=move || selected.with(|s| s.contains(&id))
                                on:change=move |ev| toggle_id(selected, id, event_target_checked(&ev))/>
                            {label}
                        </label>
                    }).collect_view()
                }}
            </div>
        </div>
    }
}

/// User-written Markdown (descriptions, footers, incidents), rendered as sanitised HTML (see `markdown_html`).
#[component]
pub fn PlainText(#[prop(into)] text: Signal<String>) -> impl IntoView {
    view! { <div class="markdown" inner_html=move || text.with(|t| markdown_html(t))></div> }
}

// ---------- pure logic ----------

fn esc_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn url_has_scheme(url: &str, schemes: &[&str]) -> bool {
    let u = url.trim_start().to_ascii_lowercase();
    schemes.iter().any(|s| u.starts_with(s))
}

/// Markdown -> HTML that is safe for `inner_html`: raw HTML in the source is shown as text, links open in a new
/// tab with `rel="noopener noreferrer"`, and only http/https/mailto links (http/https images) keep their target.
/// A single line break stays a line break.
pub fn markdown_html(src: &str) -> String {
    use pulldown_cmark::{Event, LinkType, Options, Parser, Tag, TagEnd};
    let mut dropped_link = false;
    let events = Parser::new_ext(src, Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH)
        .filter_map(|ev| {
            Some(match ev {
                Event::Html(h) | Event::InlineHtml(h) => Event::Text(h),
                Event::SoftBreak => Event::HardBreak,
                Event::Start(Tag::Link {
                    link_type,
                    dest_url,
                    title,
                    ..
                }) => {
                    let url = match link_type {
                        LinkType::Email => format!("mailto:{dest_url}"),
                        _ => dest_url.to_string(),
                    };
                    if !url_has_scheme(&url, &["http://", "https://", "mailto:"]) {
                        dropped_link = true;
                        return None;
                    }
                    let title = if title.is_empty() {
                        String::new()
                    } else {
                        format!(" title=\"{}\"", esc_attr(&title))
                    };
                    Event::Html(
                        format!(
                            "<a href=\"{}\"{title} rel=\"noopener noreferrer\" target=\"_blank\">",
                            esc_attr(&url)
                        )
                        .into(),
                    )
                }
                Event::End(TagEnd::Link) if std::mem::take(&mut dropped_link) => return None,
                Event::Start(Tag::Image {
                    link_type,
                    dest_url,
                    title,
                    id,
                }) if !url_has_scheme(&dest_url, &["http://", "https://"]) => {
                    Event::Start(Tag::Image {
                        link_type,
                        dest_url: "".into(),
                        title,
                        id,
                    })
                }
                ev => ev,
            })
        });
    let mut out = String::new();
    pulldown_cmark::html::push_html(&mut out, events);
    out
}

/// Settings defaults the upstream Settings page fills in for missing keys.
pub fn apply_settings_defaults(s: &mut JsonMap) {
    let defaults: [(&str, Value); 12] = [
        ("checkUpdate", true.into()),
        ("searchEngineIndex", false.into()),
        ("entryPage", "dashboard".into()),
        ("nscd", true.into()),
        ("prometheusApiEnabled", false.into()),
        ("keepDataPeriodDays", 365.into()),
        ("tlsExpiryNotifyDays", serde_json::json!([7, 14, 21])),
        ("domainExpiryNotifyDays", serde_json::json!([7, 14, 21])),
        ("trustProxy", false.into()),
        ("apiEnabled", false.into()),
        ("mcpEnabled", true.into()),
        ("mcpWriteEnabled", false.into()),
    ];
    for (k, v) in defaults {
        if s.get(k).is_none_or(Value::is_null) {
            s.insert(k.into(), v);
        }
    }
}

/// Adds a positive day count to a sorted, de-duplicated list (upstream addTlsExpiryNotifDay). Returns true if added.
pub fn add_expiry_day(days: &mut Vec<i64>, input: &str) -> bool {
    match input.trim().parse::<i64>() {
        Ok(d) if d > 0 && !days.contains(&d) => {
            days.push(d);
            days.sort_unstable();
            true
        }
        _ => false,
    }
}

/// `template` (i18n key `defaultNotificationName`: "My {notification} Alert ({number})") filled with the provider
/// name and the first number not used by an existing notification.
pub fn unique_default_name(template: &str, provider_name: &str, existing: &[String]) -> String {
    let base = match (provider_name.find('('), provider_name.rfind(')')) {
        (Some(a), Some(b)) if a < b => {
            format!("{}{}", &provider_name[..a], &provider_name[b + 1..])
        }
        _ => provider_name.to_string(),
    };
    let base = base.trim();
    (1..)
        .map(|n| {
            template
                .replace("{notification}", base)
                .replace("{number}", &n.to_string())
        })
        .find(|n| !existing.contains(n))
        .unwrap_or_default()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overall {
    AllUp,
    PartialDown,
    AllDown,
    Maintenance,
}

/// Status page overall status from the last beat of each monitor (upstream StatusPage.vue overallStatus).
/// None when there are no beats.
pub fn overall_status(last: impl IntoIterator<Item = Status>) -> Option<Overall> {
    let mut any = false;
    let mut has_up = false;
    let mut status = Overall::AllUp;
    for s in last {
        any = true;
        match s {
            Status::Maintenance => return Some(Overall::Maintenance),
            Status::Up => has_up = true,
            _ => status = Overall::PartialDown,
        }
    }
    if !any {
        return None;
    }
    Some(if has_up { status } else { Overall::AllDown })
}

/// QR code of `data` as an SVG document.
pub fn qr_svg(data: &str) -> Result<String, String> {
    let code = qrcode::QrCode::new(data.as_bytes()).map_err(|e| e.to_string())?;
    Ok(code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(200, 200)
        .build())
}

/// Badge CSS class of a computed maintenance status (upstream ManageMaintenance).
pub fn maintenance_status_badge(status: &str) -> &'static str {
    match status {
        "under-maintenance" => "bg-maintenance",
        "scheduled" => "bg-warning",
        _ => "bg-secondary",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overall() {
        assert_eq!(overall_status([]), None);
        assert_eq!(
            overall_status([Status::Up, Status::Up]),
            Some(Overall::AllUp)
        );
        assert_eq!(
            overall_status([Status::Up, Status::Down]),
            Some(Overall::PartialDown)
        );
        assert_eq!(
            overall_status([Status::Down, Status::Pending]),
            Some(Overall::AllDown)
        );
        assert_eq!(
            overall_status([Status::Down, Status::Maintenance]),
            Some(Overall::Maintenance)
        );
    }

    #[test]
    fn expiry_days() {
        let mut d = vec![7, 21];
        assert!(add_expiry_day(&mut d, "14"));
        assert!(!add_expiry_day(&mut d, "14"));
        assert!(!add_expiry_day(&mut d, "0"));
        assert!(!add_expiry_day(&mut d, "x"));
        assert_eq!(d, vec![7, 14, 21]);
    }

    #[test]
    fn default_name() {
        const TEMPLATE: &str = "My {notification} Alert ({number})";
        let existing = vec!["My Discord Alert (1)".to_string()];
        assert_eq!(
            unique_default_name(TEMPLATE, "Discord", &existing),
            "My Discord Alert (2)"
        );
        assert_eq!(
            unique_default_name(TEMPLATE, "Line Messenger (LINE)", &[]),
            "My Line Messenger Alert (1)"
        );
    }

    #[test]
    fn defaults_fill_missing_only() {
        let mut s = JsonMap::new();
        s.insert("keepDataPeriodDays".into(), 30.into());
        apply_settings_defaults(&mut s);
        assert_eq!(s["keepDataPeriodDays"], 30);
        assert_eq!(s["entryPage"], "dashboard");
    }

    #[test]
    fn tz_round_trip_across_dst() {
        // Zone at +1h before 2026-03-29T01:00Z and +2h after (Europe/Berlin-like).
        let switch = NaiveDate::from_ymd_opt(2026, 3, 29)
            .and_then(|d| d.and_hms_opt(1, 0, 0))
            .map(|d| d.and_utc());
        let switch = switch.map(|d| d.timestamp_millis()).unwrap_or_default();
        let off = |ms: i64| if ms < switch { 3_600_000 } else { 7_200_000 };
        let wall = |s: &str| NaiveDateTime::parse_from_str(s, DATETIME_LOCAL).ok();
        let w = wall("2026-03-29T04:00");
        let utc = w.and_then(|w| wall_to_utc(w, off));
        assert_eq!(
            utc.map(|u| u.to_rfc3339()),
            Some("2026-03-29T02:00:00+00:00".into())
        );
        assert_eq!(utc.map(|u| utc_to_wall(u, off)), w);
        let w = wall("2026-03-28T23:30");
        let utc = w.and_then(|w| wall_to_utc(w, off));
        assert_eq!(
            utc.map(|u| u.to_rfc3339()),
            Some("2026-03-28T22:30:00+00:00".into())
        );
    }

    #[test]
    fn b64url() {
        assert_eq!(
            b64url_decode("aGVsbG8_-w"),
            Some(vec![104, 101, 108, 108, 111, 63, 251])
        );
        assert_eq!(b64url_decode("aGk="), Some(b"hi".to_vec()));
        assert_eq!(b64url_decode("a*"), None);
    }

    #[test]
    fn markdown_renders_and_sanitises() {
        let h = markdown_html(
            "# Title\n\n**bold** [site](https://example.com \"t\") <me@example.com>\nnext",
        );
        assert!(h.contains("<h1>Title</h1>"));
        assert!(h.contains("<strong>bold</strong>"));
        assert!(h.contains(
            r#"<a href="https://example.com" title="t" rel="noopener noreferrer" target="_blank">site</a>"#
        ));
        assert!(h.contains(r#"<a href="mailto:me@example.com""#));
        assert!(h.contains("<br />"));

        // Raw HTML is never passed through.
        let h = markdown_html(
            "<script>alert(1)</script>\n\nhi <img src=x onerror=alert(1)> <b onclick=\"x()\">b</b>",
        );
        assert!(!h.contains("<script") && !h.contains("<img") && !h.contains("<b "));
        assert!(h.contains("&lt;script&gt;") && h.contains("&lt;img src=x onerror"));

        // Script-ish and unknown link targets lose the link, the text stays.
        for src in [
            "[x](javascript:alert(1))",
            "[x](JaVaScRiPt:alert(1))",
            "[x](data:text/html,<script>1</script>)",
            "[x](vbscript:x)",
            "<javascript:alert(1)>",
            "[x]( javascript:alert(1))",
            "[x][r]\n\n[r]: javascript:alert(1)",
        ] {
            let h = markdown_html(src);
            assert!(!h.contains("<a "), "{src} -> {h}");
            assert!(!h.contains("href"), "{src} -> {h}");
        }
        // Attribute breakout attempts stay inside the quoted attribute.
        let h = markdown_html("[x](https://a.example/\"onmouseover=\"alert(1))");
        assert!(!h.contains("\"onmouseover"), "{h}");
        let h = markdown_html("[x](https://a.example 'a\" onclick=\"x')");
        assert!(!h.contains("\" onclick"), "{h}");
        let h = markdown_html("![alt](javascript:alert(1))");
        assert!(!h.contains("javascript:"), "{h}");
    }

    #[test]
    fn qr() {
        assert!(qr_svg("otpauth://totp/x?secret=ABC").is_ok_and(|s| s.contains("<svg")));
    }
}
