//! Maintenance create/edit/clone (/add-maintenance, /maintenance/:id/edit, /maintenance/clone/:id; upstream
//! pages/EditMaintenance.vue).
//! OWNER: web-admin agent.
//!
//! Dates: `start_date`/`end_date` are UTC instants. The form edits them as wall-clock time in the maintenance's
//! timezone (the chosen zone, the server zone for SAME_AS_SERVER), converted with the browser's Intl data.
use chrono::{Duration, NaiveDateTime};
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_location, use_navigate, use_params_map};
use ruptime_core::{Maintenance, ServerInfo, StatusPage};
use serde_json::Value;

use crate::api;
use crate::components::admin::common::{
    DATETIME_LOCAL, MultiPicker, options, timezone_list, tz_offset_ms, utc_to_wall, wall_to_utc,
};
use crate::components::confirm::confirm;
use crate::components::layout::Layout;
use crate::components::toast::{toast_error, toast_result};
use crate::i18n::{t, tf, tn};
use crate::state::app;

const WEEKDAYS: [(i32, &str); 7] = [
    (1, "weekdayShortMon"),
    (2, "weekdayShortTue"),
    (3, "weekdayShortWed"),
    (4, "weekdayShortThu"),
    (5, "weekdayShortFri"),
    (6, "weekdayShortSat"),
    (7, "weekdayShortSun"),
];
const LAST_DAYS: [&str; 4] = ["lastDay1", "lastDay2", "lastDay3", "lastDay4"];
const QUICK_MINUTES: [i64; 8] = [15, 30, 60, 120, 240, 480, 720, 1440];

/// IANA zone a maintenance timezone option stands for.
fn zone_of(option: &str, server_tz: &str) -> String {
    match option {
        "" | "SAME_AS_SERVER" => {
            if server_tz.is_empty() {
                "UTC".into()
            } else {
                server_tz.into()
            }
        }
        z => z.into(),
    }
}

/// Duration between two datetime-local values, in minutes.
fn minutes_between(a: &str, b: &str) -> Option<i64> {
    let a = NaiveDateTime::parse_from_str(a, DATETIME_LOCAL).ok()?;
    let b = NaiveDateTime::parse_from_str(b, DATETIME_LOCAL).ok()?;
    Some((b - a).num_minutes())
}

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];

fn cron_num(s: &str, min: usize, max: usize) -> Option<usize> {
    s.parse().ok().filter(|n| (min..=max).contains(n))
}

fn cron_step(s: &str) -> Option<usize> {
    s.strip_prefix("*/")?.parse().ok().filter(|n| *n > 0)
}

/// A number in `first..first + names.len()` or a three-letter name -> the full name.
fn cron_name(s: &str, names: &[&'static str], first: usize) -> Option<&'static str> {
    match s.parse::<usize>() {
        Ok(n) => names.get(n.checked_sub(first)?).copied(),
        Err(_) => names
            .iter()
            .copied()
            .find(|d| s.len() == 3 && d[..3].eq_ignore_ascii_case(s)),
    }
}

/// "1,3-5" -> "1, 3 through 5", every value mapped by `item`.
fn cron_list(field: &str, item: impl Fn(&str) -> Option<String>) -> Option<String> {
    let mut parts = field
        .split(',')
        .map(|p| match p.split_once('-') {
            Some((a, b)) => Some(format!("{} through {}", item(a)?, item(b)?)),
            None => item(p),
        })
        .collect::<Option<Vec<_>>>()?;
    let last = parts.pop()?;
    Some(if parts.is_empty() {
        last
    } else {
        format!("{} and {last}", parts.join(", "))
    })
}

/// Plain-words description of a 5-field cron expression (upstream uses cronstrue); None for shapes it does not
/// cover. shortcut: English only and common shapes only, port cronstrue's locales if translations are wanted.
pub fn describe_cron(expr: &str) -> Option<String> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    let [min, hour, dom, mon, dow] = fields[..] else {
        return None;
    };
    let every_min = || match min {
        "*" => Some("Every minute".to_string()),
        _ => Some(format!("Every {} minutes", cron_step(min)?)),
    };
    let m = cron_num(min, 0, 59);
    let mut out = match (m, cron_num(hour, 0, 23), cron_step(hour)) {
        (None, None, None) if hour == "*" => every_min()?,
        (Some(m), None, None) if hour == "*" => format!("At {m} minutes past the hour"),
        (Some(m), Some(h), _) => format!("At {h:02}:{m:02}"),
        (Some(0), None, Some(n)) => format!("Every {n} hours"),
        (Some(m), None, Some(n)) => format!("At {m} minutes past the hour, every {n} hours"),
        (None, Some(h), _) => format!("{}, between {h:02}:00 and {h:02}:59", every_min()?),
        _ => return None,
    };
    match dom {
        "*" => {}
        d if d.starts_with("*/") => out += &format!(", every {} days", cron_step(d)?),
        d => {
            let days = cron_list(d, |x| cron_num(x, 1, 31).map(|n| n.to_string()))?;
            out += &format!(", on day {days} of the month");
        }
    }
    if dow != "*" {
        let days = cron_list(dow, |x| {
            // 7 is Sunday too.
            cron_name(if x == "7" { "0" } else { x }, &DAYS, 0).map(String::from)
        })?;
        out += &format!(", only on {days}");
    }
    if mon != "*" {
        let months = cron_list(mon, |x| cron_name(x, &MONTHS, 1).map(String::from))?;
        out += &format!(", only in {months}");
    }
    Some(out)
}

#[derive(Clone)]
struct Loaded {
    zone: String,
    start: String,
    end: String,
    start_at: Option<chrono::DateTime<chrono::Utc>>,
    end_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[component]
pub fn MaintenanceEdit() -> impl IntoView {
    view! { <Layout><Editor/></Layout> }
}

#[component]
fn Editor() -> impl IntoView {
    let params = use_params_map();
    let id = params
        .with_untracked(|p| p.get("id"))
        .and_then(|s| s.parse::<i64>().ok());
    // Clone route: load the source, save as a new maintenance.
    let clone = use_location()
        .pathname
        .get_untracked()
        .starts_with("/maintenance/clone/");
    let navigate = use_navigate();
    let m = RwSignal::new(Maintenance {
        strategy: "single".into(),
        active: true,
        cron: Some("30 3 * * *".into()),
        duration: Some(60),
        interval_day: Some(1),
        start_time: Some("02:00".into()),
        end_time: Some("03:00".into()),
        timezone: Some("SAME_AS_SERVER".into()),
        ..Default::default()
    });
    // datetime-local strings, wall time in the maintenance zone; filled once the zone is known.
    let start = RwSignal::new(String::new());
    let end = RwSignal::new(String::new());
    // As loaded: (zone, start text, end text, start instant, end instant). Unchanged fields keep their instant,
    // so ambiguous wall times (DST fall-back) survive an edit of other fields.
    let loaded_dates = StoredValue::new(None::<Loaded>);
    // The form stays disabled on the edit route until the record has loaded.
    let ready = RwSignal::new(id.is_none());
    let monitors = RwSignal::new(Vec::<i64>::new());
    let pages = RwSignal::new(Vec::<i64>::new());
    let all_pages = RwSignal::new(false);
    let page_list = RwSignal::new(Vec::<StatusPage>::new());
    let server_tz = RwSignal::new(String::new());
    let processing = RwSignal::new(false);
    let zones = StoredValue::new(timezone_list());

    spawn_local(async move {
        let (info, sp) = futures::join!(
            api::get::<ServerInfo>("/api/server-info"),
            api::get::<Vec<StatusPage>>("/api/status-pages")
        );
        let info = info.unwrap_or_default();
        server_tz.set(info.server_timezone.clone());
        let sp = sp.unwrap_or_default();
        let sp_count = sp.len();
        page_list.set(sp);
        let Some(id) = id else {
            // New maintenance: now .. now+1h in the server zone (the default SAME_AS_SERVER), unless already typed.
            let zone = zone_of("", &info.server_timezone);
            let now = chrono::Utc::now();
            let wall = |d| {
                utc_to_wall(d, |ms| tz_offset_ms(&zone, ms))
                    .format(DATETIME_LOCAL)
                    .to_string()
            };
            if start.get_untracked().is_empty() && end.get_untracked().is_empty() {
                start.set(wall(now));
                end.set(wall(now + Duration::hours(1)));
            }
            return;
        };
        match api::get::<Maintenance>(&format!("/api/maintenance/{id}")).await {
            Ok(mut x) => {
                if clone {
                    x.id = 0;
                    x.title = tf("cloneOf", &[&x.title]);
                }
                let zone = zone_of(x.timezone.as_deref().unwrap_or(""), &info.server_timezone);
                let wall = |d| {
                    utc_to_wall(d, |ms| tz_offset_ms(&zone, ms))
                        .format(DATETIME_LOCAL)
                        .to_string()
                };
                let (s, e) = (
                    x.start_date.map(wall).unwrap_or_default(),
                    x.end_date.map(wall).unwrap_or_default(),
                );
                loaded_dates.set_value(Some(Loaded {
                    zone,
                    start: s.clone(),
                    end: e.clone(),
                    start_at: x.start_date,
                    end_at: x.end_date,
                }));
                start.set(s);
                end.set(e);
                ready.set(true);
                monitors.set(x.monitor_ids.clone());
                pages.set(x.status_page_ids.clone());
                all_pages.set(sp_count > 0 && x.status_page_ids.len() == sp_count);
                m.set(x);
            }
            Err(e) => toast_error(e),
        }
    });

    let strategy = move || m.with(|m| m.strategy.clone());
    let recurring = move || strategy().starts_with("recurring-");
    let dated = move || strategy() != "manual";

    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let mut x = m.get_untracked();
        x.monitor_ids = monitors.get_untracked();
        x.status_page_ids = if all_pages.get_untracked() {
            page_list.with_untracked(|l| l.iter().map(|p| p.id).collect())
        } else {
            pages.get_untracked()
        };
        if x.monitor_ids.is_empty() && x.status_page_ids.is_empty() {
            toast_error(t("noMonitorsOrStatusPagesSelectedError"));
            return;
        }
        let zone = zone_of(
            x.timezone.as_deref().unwrap_or(""),
            &server_tz.get_untracked(),
        );
        let to_utc = |s: &str| {
            NaiveDateTime::parse_from_str(s, DATETIME_LOCAL)
                .ok()
                .and_then(|w| wall_to_utc(w, |ms| tz_offset_ms(&zone, ms)))
        };
        let (s, e) = (start.get_untracked(), end.get_untracked());
        let prev = loaded_dates.get_value().filter(|l| l.zone == zone);
        x.start_date = match &prev {
            Some(l) if l.start == s => l.start_at,
            _ => to_utc(&s),
        };
        x.end_date = match &prev {
            Some(l) if l.end == e => l.end_at,
            _ => to_utc(&e),
        };
        if x.strategy == "single" && (x.start_date.is_none() || x.end_date.is_none()) {
            toast_error(t("Effective Date Range"));
            return;
        }
        if x.strategy == "manual" {
            x.start_date = None;
            x.end_date = None;
        }
        // Computed by the server on reads.
        x.status.clear();
        x.created_at = None;
        x.timeslots.clear();
        x.timezone_offset = None;
        x.duration_minutes = None;
        let navigate = navigate.clone();
        spawn_local(async move {
            let mut x = x;
            if x.monitor_ids.is_empty() && !confirm(t("noMonitorsSelectedWarning")).await {
                return;
            }
            processing.set(true);
            // Create vs update follows the route, never the draft's id.
            let res = match id.filter(|_| !clone) {
                Some(id) => {
                    x.id = id;
                    api::put::<_, Maintenance>(&format!("/api/maintenance/{id}"), &x).await
                }
                None => {
                    x.id = 0;
                    api::post::<_, Maintenance>("/api/maintenance", &x).await
                }
            };
            processing.set(false);
            if toast_result(res, &t("Saved.")).is_ok() {
                navigate("/maintenance", Default::default());
            }
        });
    };

    let monitor_options = Signal::derive(move || {
        let mut v: Vec<(i64, String)> = app()
            .monitors
            .with(|m| m.values().map(|m| (m.id, m.name.clone())).collect());
        v.sort_by_key(|(_, n)| n.to_lowercase());
        v
    });
    let page_options = Signal::derive(move || {
        page_list.with(|l| {
            l.iter()
                .map(|p| (p.id, p.title.clone()))
                .collect::<Vec<_>>()
        })
    });
    let set_str = move |f: fn(&mut Maintenance, Option<String>)| {
        move |ev: leptos::ev::Event| {
            let v = event_target_value(&ev);
            m.update(|m| f(m, (!v.is_empty()).then_some(v)))
        }
    };

    view! {
        <div>
            <h1 class="mb-3">{move || t(if clone { "Clone Maintenance" } else if id.is_some() { "Edit Maintenance" } else { "Schedule Maintenance" })}</h1>
            <form on:submit=submit>
                <div class="shadow-box p-4">
                    <div class="my-3">
                        <label for="name" class="form-label">{move || t("Title")}</label>
                        <input id="name" class="form-control" required prop:value=move || m.with(|m| m.title.clone())
                            on:input=move |ev| m.update(|m| m.title = event_target_value(&ev))/>
                    </div>
                    <div class="my-3">
                        <label for="description" class="form-label">{move || t("Description")}</label>
                        <textarea id="description" class="form-control" rows="5" prop:value=move || m.with(|m| m.description.clone())
                            on:input=move |ev| m.update(|m| m.description = event_target_value(&ev))></textarea>
                    </div>

                    <h2 class="mt-5">{move || t("Affected Monitors")}</h2>
                    <MultiPicker options=monitor_options selected=monitors placeholder=t("Pick Affected Monitors...")/>
                    <div class="form-check mt-2">
                        <input id="maintenance-notify" type="checkbox" class="form-check-input"
                            prop:checked=move || m.with(|m| m.notify)
                            on:change=move |ev| m.update(|m| m.notify = event_target_checked(&ev))/>
                        <label class="form-check-label" for="maintenance-notify">{move || t("maintenanceNotifyLabel")}</label>
                        <div class="form-text">{move || t("maintenanceNotifyHelp")}</div>
                    </div>

                    <h2 class="mt-5">{move || t("Status Pages")}</h2>
                    <p>{move || t("affectedStatusPages")}</p>
                    <div class="form-check mb-2">
                        <input id="show-on-all-pages" type="checkbox" class="form-check-input" bind:checked=all_pages/>
                        <label class="form-check-label" for="show-on-all-pages">{move || t("All Status Pages")}</label>
                    </div>
                    <Show when=move || !all_pages.get()>
                        <MultiPicker options=page_options selected=pages placeholder=t("Select status pages...")/>
                    </Show>

                    <h2 class="mt-5">{move || t("Date and Time")}</h2>
                    <div class="my-3">
                        <label for="strategy" class="form-label">{move || t("Strategy")}</label>
                        <select id="strategy" class="form-select" prop:value=strategy
                            on:change=move |ev| m.update(|m| m.strategy = event_target_value(&ev))>
                            {move || {
                                let rec = |k: &str| format!("{} - {}", t("Recurring"), t(k));
                                let list = vec![
                                    ("manual".to_string(), t("strategyManual")),
                                    ("single".to_string(), t("Single Maintenance Window")),
                                    ("cron".to_string(), t("cronExpression")),
                                    ("recurring-interval".to_string(), rec("recurringInterval")),
                                    ("recurring-weekday".to_string(), rec("dayOfWeek")),
                                    ("recurring-day-of-month".to_string(), rec("dayOfMonth")),
                                ];
                                options(list, Signal::derive(strategy))
                            }}
                        </select>
                    </div>

                    <Show when=move || strategy() == "cron">
                        <div class="my-3">
                            <label for="cron" class="form-label">{move || t("cronExpression")}</label>
                            {move || m.with(|m| describe_cron(m.cron.as_deref().unwrap_or(""))).map(|d| view! {
                                <p>{t("cronScheduleDescription").replace("{description}", &d)}</p>
                            })}
                            <input id="cron" class="form-control" required prop:value=move || m.with(|m| m.cron.clone().unwrap_or_default())
                                on:input=set_str(|m, v| m.cron = v)/>
                            <div class="form-text">{move || t("minute hour day-of-month month day-of-week")}</div>
                        </div>
                        <div class="my-3">
                            <label for="duration" class="form-label">{move || t("Duration (Minutes)")}</label>
                            <input id="duration" type="number" class="form-control" required min="1" step="1"
                                prop:value=move || m.with(|m| m.duration.map(|d| d.to_string()).unwrap_or_default())
                                on:input=move |ev| m.update(|m| m.duration = event_target_value(&ev).parse().ok())/>
                        </div>
                    </Show>

                    <Show when=move || strategy() == "recurring-interval">
                        <div class="my-3">
                            <label for="interval-day" class="form-label">
                                {move || t("recurringInterval")}
                                {move || m.with(|m| m.interval_day).filter(|d| *d >= 1).map(|d| {
                                    format!(" ({})", tn("recurringIntervalMessage", d.into()).replace("{0}", &d.to_string()))
                                })}
                            </label>
                            <input id="interval-day" type="number" class="form-control" required min="1" max="3650" step="1"
                                prop:value=move || m.with(|m| m.interval_day.map(|d| d.to_string()).unwrap_or_default())
                                on:input=move |ev| m.update(|m| m.interval_day = event_target_value(&ev).parse().ok())/>
                        </div>
                    </Show>

                    <Show when=move || strategy() == "recurring-weekday">
                        <div class="my-3">
                            <label class="form-label">{move || t("dayOfWeek")}</label>
                            <div class="weekday-picker d-flex flex-wrap gap-3">
                                {WEEKDAYS.iter().map(|(v, key)| {
                                    let v = *v;
                                    let id = format!("weekday{v}");
                                    view! {
                                        <div class="form-check form-check-inline">
                                            <input id=id.clone() type="checkbox" class="form-check-input"
                                                prop:checked=move || m.with(|m| m.weekdays.contains(&v))
                                                on:change=move |ev| m.update(|m| {
                                                    m.weekdays.retain(|d| *d != v);
                                                    if event_target_checked(&ev) { m.weekdays.push(v); m.weekdays.sort_unstable(); }
                                                })/>
                                            <label class="form-check-label" for=id>{move || t(key)}</label>
                                        </div>
                                    }
                                }).collect_view()}
                            </div>
                        </div>
                    </Show>

                    <Show when=move || strategy() == "recurring-day-of-month">
                        <div class="my-3">
                            <label class="form-label">{move || t("dayOfMonth")}</label>
                            <div class="day-picker d-flex flex-wrap gap-2">
                                {(1..=31).map(|d: i64| day_box(m, Value::from(d), d.to_string())).collect_view()}
                            </div>
                            <div class="mt-2">
                                {LAST_DAYS.iter().map(|k| day_box(m, Value::from(*k), t(k))).collect_view()}
                            </div>
                        </div>
                    </Show>

                    <Show when=recurring>
                        <div class="my-3">
                            <label class="form-label">{move || t("Maintenance Time Window of a Day")}</label>
                            <div class="d-flex gap-2 align-items-center">
                                <input type="time" class="form-control" required aria-label=move || t("Start time")
                                    prop:value=move || m.with(|m| m.start_time.clone().unwrap_or_default())
                                    on:input=set_str(|m, v| m.start_time = v)/>
                                "–"
                                <input type="time" class="form-control" required aria-label=move || t("End time")
                                    prop:value=move || m.with(|m| m.end_time.clone().unwrap_or_default())
                                    on:input=set_str(|m, v| m.end_time = v)/>
                            </div>
                        </div>
                    </Show>

                    <Show when=dated>
                        <div class="my-3">
                            <label for="timezone" class="form-label">{move || t("Timezone")}</label>
                            <select id="timezone" class="form-select" prop:value=move || m.with(|m| m.timezone.clone().unwrap_or_else(|| "SAME_AS_SERVER".into()))
                                on:change=set_str(|m, v| m.timezone = v)>
                                {move || {
                                    let head = [
                                        ("SAME_AS_SERVER".to_string(), format!("{} ({})", t("sameAsServerTimezone"), server_tz.get())),
                                        ("UTC".to_string(), "UTC".to_string()),
                                    ];
                                    let list = head.into_iter().chain(zones.with_value(|z| z.iter().map(|z| (z.clone(), z.clone())).collect::<Vec<_>>())).collect();
                                    options(list, Signal::derive(move || m.with(|m| m.timezone.clone().unwrap_or_else(|| "SAME_AS_SERVER".into()))))
                                }}
                            </select>
                        </div>
                        <div class="my-3">
                            <Show when=move || strategy() != "single">
                                <label class="form-label">{move || t("Effective Date Range")}</label>
                            </Show>
                            <div class="row">
                                <div class="col">
                                    <input type="datetime-local" class="form-control" max="9999-12-31T23:59" aria-label=move || t("Start")
                                        required=move || strategy() == "single" bind:value=start/>
                                </div>
                                <div class="col">
                                    <input type="datetime-local" class="form-control" max="9999-12-31T23:59" aria-label=move || t("End")
                                        required=move || strategy() == "single" bind:value=end/>
                                </div>
                            </div>
                        </div>
                    </Show>

                    <Show when=move || strategy() == "single">
                        <div class="d-flex flex-wrap gap-2 my-3">
                            {QUICK_MINUTES.iter().map(|min| {
                                let min = *min;
                                let current = move || minutes_between(&start.get(), &end.get()) == Some(min);
                                let label = move || if min < 60 { tn("minuteShort", min) } else { tn("hours", min / 60) };
                                view! {
                                    <button type="button" class="btn btn-sm" class:btn-primary=current class:btn-outline-primary=move || !current()
                                        disabled=current on:click=move |_| {
                                            match NaiveDateTime::parse_from_str(&start.get_untracked(), DATETIME_LOCAL) {
                                                Ok(s) => end.set((s + Duration::minutes(min)).format(DATETIME_LOCAL).to_string()),
                                                Err(_) => toast_error(t("Please set start time first")),
                                            }
                                        }>{label}</button>
                                }
                            }).collect_view()}
                        </div>
                    </Show>

                    <div class="mt-5 mb-1">
                        <button class="btn btn-primary" type="submit" disabled=move || processing.get() || !ready.get()>{move || t("Save")}</button>
                    </div>
                </div>
            </form>
        </div>
    }
}

fn day_box(m: RwSignal<Maintenance>, value: Value, label: String) -> impl IntoView {
    let id = format!("day-{}", value.to_string().trim_matches('"'));
    let v2 = value.clone();
    view! {
        <div class="form-check form-check-inline">
            <input id=id.clone() type="checkbox" class="form-check-input"
                prop:checked=move || m.with(|m| m.days_of_month.contains(&value))
                on:change=move |ev| m.update(|m| {
                    m.days_of_month.retain(|d| *d != v2);
                    if event_target_checked(&ev) {
                        m.days_of_month.push(v2.clone());
                    }
                })/>
            <label class="form-check-label" for=id>{label}</label>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zones() {
        assert_eq!(zone_of("SAME_AS_SERVER", "Europe/Berlin"), "Europe/Berlin");
        assert_eq!(zone_of("SAME_AS_SERVER", ""), "UTC");
        assert_eq!(zone_of("Asia/Tokyo", "Europe/Berlin"), "Asia/Tokyo");
    }

    #[test]
    fn cron_descriptions() {
        let d = |s| describe_cron(s);
        assert_eq!(d("* * * * *").as_deref(), Some("Every minute"));
        assert_eq!(d("*/5 * * * *").as_deref(), Some("Every 5 minutes"));
        assert_eq!(
            d("15 * * * *").as_deref(),
            Some("At 15 minutes past the hour")
        );
        assert_eq!(d("0 */2 * * *").as_deref(), Some("Every 2 hours"));
        assert_eq!(d("30 3 * * *").as_deref(), Some("At 03:30"));
        assert_eq!(
            d("*/10 4 * * *").as_deref(),
            Some("Every 10 minutes, between 04:00 and 04:59")
        );
        assert_eq!(
            d("0 2 * * 1-5").as_deref(),
            Some("At 02:00, only on Monday through Friday")
        );
        assert_eq!(
            d("0 2 * * sun,7,WED").as_deref(),
            Some("At 02:00, only on Sunday, Sunday and Wednesday")
        );
        assert_eq!(
            d("5 4 1,15 * *").as_deref(),
            Some("At 04:05, on day 1 and 15 of the month")
        );
        assert_eq!(
            d("0 0 */2 1,jun *").as_deref(),
            Some("At 00:00, every 2 days, only in January and June")
        );
        // Exotic or invalid patterns give nothing.
        for bad in [
            "",
            "* * * *",
            "61 * * * *",
            "0 25 * * *",
            "0 0 L * *",
            "0 0 * * 8",
            "0 0 * 13 *",
            "0 0 ? * MON#2",
            "1,2 3 * * *",
            "@daily",
        ] {
            assert_eq!(d(bad), None, "{bad}");
        }
    }

    #[test]
    fn quick_duration() {
        assert_eq!(
            minutes_between("2026-12-01T10:00", "2026-12-01T11:30"),
            Some(90)
        );
        assert_eq!(minutes_between("", "2026-12-01T11:30"), None);
    }
}
