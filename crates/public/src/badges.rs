//! `/api/badge/{id}/...` monitor badges (upstream api-router.js badge routes).
use std::collections::HashMap;

use axum::extract::{Path, Query, State};
use axum::http::header;
use axum::response::{IntoResponse, Response};
use ruptime_core::Status;
use ruptime_state::AppState;
use sqlx::PgPool;

use crate::badge::{Badge, filter_and_join, make_badge, percentage_to_color, to_precision4};
use crate::{Fail, Params, latest_heartbeat, param, parse_float, parse_int, tls_info};

// upstream src/util.ts `badgeConstants`
pub const NA_COLOR: &str = "#999";
pub const UP_COLOR: &str = "#66c20a";
const WARN_COLOR: &str = "#eed202";
pub const DOWN_COLOR: &str = "#c2290a";
const PENDING_COLOR: &str = "#f8a306";
const MAINTENANCE_COLOR: &str = "#1747f5";
const PING_COLOR: &str = "blue";
pub const DEFAULT_STYLE: &str = "flat";

/// Badge values before rendering (upstream `badgeValues`).
pub struct Values {
    pub label: String,
    pub message: String,
    pub color: Option<String>,
    pub label_color: Option<String>,
    pub style: String,
}

impl Values {
    pub fn na(style: &str) -> Self {
        Values {
            label: String::new(),
            message: "N/A".into(),
            color: Some(NA_COLOR.into()),
            label_color: None,
            style: style.into(),
        }
    }
}

/// Render as `image/svg+xml`; an invalid style becomes upstream's 403 error JSON.
pub fn svg_response(v: &Values, cors: bool) -> Result<Response, Fail> {
    let svg = make_badge(&Badge {
        label: &v.label,
        message: &v.message,
        color: v.color.as_deref(),
        label_color: v.label_color.as_deref(),
        style: &v.style,
    })
    .map_err(Fail)?;
    let mut res = (
        [(header::CONTENT_TYPE, "image/svg+xml; charset=utf-8")],
        svg,
    )
        .into_response();
    if cors {
        // upstream `allowAllOrigin`
        let h = res.headers_mut();
        h.insert(
            header::ACCESS_CONTROL_ALLOW_ORIGIN,
            header::HeaderValue::from_static("*"),
        );
        h.insert(
            header::ACCESS_CONTROL_ALLOW_METHODS,
            header::HeaderValue::from_static("GET, PUT, POST, DELETE, OPTIONS"),
        );
        h.insert(
            header::ACCESS_CONTROL_ALLOW_HEADERS,
            header::HeaderValue::from_static("Origin, X-Requested-With, Content-Type, Accept"),
        );
    }
    Ok(res)
}

fn monitor_id(path: &HashMap<String, String>) -> Result<i64, Fail> {
    path.get("id")
        .and_then(|s| parse_int(s))
        .ok_or_else(|| Fail("Invalid monitor ID".into()))
}

/// upstream `isMonitorPublic`: the monitor is in a public group of any status page.
async fn is_monitor_public(db: &PgPool, id: i64) -> sqlx::Result<bool> {
    sqlx::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM status_page_group_monitors gm JOIN status_page_groups g ON g.id = gm.group_id
         WHERE gm.monitor_id = $1 AND g.public)",
    )
    .bind(id)
    .fetch_one(db)
    .await
}

/// Badge duration as upstream: default "24h", a bare number means hours.
fn duration_param(path: &HashMap<String, String>) -> String {
    let d = path.get("duration").map_or("24h", String::as_str);
    if !d.is_empty() && d.bytes().all(|b| b.is_ascii_digit()) {
        format!("{d}h")
    } else {
        d.to_string()
    }
}

/// A badge window in the unit of upstream's bucket tier (`UptimeCalculator.getData(num, type)`).
#[derive(Debug, PartialEq, Clone, Copy)]
enum Window {
    Minutes(i64),
    Hours(i64),
    Days(i64),
}

/// upstream `UptimeCalculator.getDataByDuration`, with the limits and error texts of `getData`.
fn window(duration: &str) -> Result<Window, Fail> {
    let split = duration.len().saturating_sub(1);
    let (num, unit) = (
        duration.get(..split).unwrap_or(""),
        duration.get(split..).unwrap_or(""),
    );
    if num.is_empty() || !num.bytes().all(|b| b.is_ascii_digit()) {
        return Err(Fail(format!("Invalid duration: {duration}")));
    }
    // All digits, so only an overflow fails; it is beyond every limit anyway.
    let n: i64 = num.parse().unwrap_or(i64::MAX);
    let days = |factor: i64| Window::Days(n.saturating_mul(factor));
    let w = match unit {
        "m" => Window::Minutes(n),
        "h" => Window::Hours(n),
        "d" => days(1),
        "w" => days(7),
        "M" => days(30),
        "y" => days(365),
        _ => {
            return Err(Fail(format!(
                "Unsupported unit ({unit}) for badge duration {duration}"
            )));
        }
    };
    let (value, unit, max) = match w {
        Window::Minutes(v) => (v, "minutes", 1440),
        Window::Hours(v) => (v, "hours", 720),
        Window::Days(v) => (v, "days", 365),
    };
    if value > max {
        return Err(Fail(format!("The maximum number of {unit} is {max}")));
    }
    Ok(w)
}

// The engine wants at least one bucket; upstream's empty window of 0 reads the same last bucket.
async fn window_uptime(db: &PgPool, id: i64, w: Window) -> anyhow::Result<f64> {
    use ruptime_engine::uptime::{uptime, uptime_days, uptime_minutes};
    match w {
        Window::Minutes(n) => uptime_minutes(db, id, n.max(1)).await,
        Window::Hours(n) => uptime(db, id, n.max(1)).await,
        Window::Days(n) => uptime_days(db, id, n.max(1)).await,
    }
}

async fn window_ping(db: &PgPool, id: i64, w: Window) -> anyhow::Result<Option<f64>> {
    use ruptime_engine::uptime::{avg_ping, avg_ping_days, avg_ping_minutes};
    match w {
        Window::Minutes(n) => avg_ping_minutes(db, id, n.max(1)).await,
        Window::Hours(n) => avg_ping(db, id, n.max(1)).await,
        Window::Days(n) => avg_ping_days(db, id, n.max(1)).await,
    }
}

/// The label text before the unit (`requestedDuration.slice(0, -1)`), so "7d" reads "7" like upstream.
fn duration_number(duration: &str) -> &str {
    duration
        .get(..duration.len().saturating_sub(1))
        .unwrap_or("")
}

pub async fn status(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    Query(q): Params,
) -> Result<Response, Fail> {
    let p = |k| param(&q, k);
    let style = p("style").unwrap_or(DEFAULT_STYLE);
    let id = monitor_id(&path)?;
    let mut v = Values::na(style);
    if is_monitor_public(&state.db, id).await? {
        let override_value = p("value").map(|s| parse_int(s).and_then(|n| i16::try_from(n).ok()));
        // shortcut: a public monitor without any beat gets "N/A" (upstream fails with a 403 TypeError).
        let state_value = match override_value {
            Some(v) => v,
            None => latest_heartbeat(&state.db, id)
                .await?
                .map(|b| i16::from(b.status)),
        };
        v.label = p("label").unwrap_or("Status").into();
        let (color, message) = match state_value.and_then(|s| Status::try_from(s).ok()) {
            Some(Status::Down) => (
                p("downColor").unwrap_or(DOWN_COLOR),
                p("downLabel").unwrap_or("Down"),
            ),
            Some(Status::Up) => (
                p("upColor").unwrap_or(UP_COLOR),
                p("upLabel").unwrap_or("Up"),
            ),
            Some(Status::Pending) => (
                p("pendingColor").unwrap_or(PENDING_COLOR),
                p("pendingLabel").unwrap_or("Pending"),
            ),
            Some(Status::Maintenance) => (
                p("maintenanceColor").unwrap_or(MAINTENANCE_COLOR),
                p("maintenanceLabel").unwrap_or("Maintenance"),
            ),
            None => (NA_COLOR, "N/A"),
        };
        v.color = Some(color.into());
        v.message = message.into();
    }
    svg_response(&v, true)
}

pub async fn uptime(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    Query(q): Params,
) -> Result<Response, Fail> {
    let p = |k| param(&q, k);
    let style = p("style").unwrap_or(DEFAULT_STYLE);
    let id = monitor_id(&path)?;
    let duration = duration_param(&path);
    let mut v = Values::na(style);
    if is_monitor_public(&state.db, id).await? {
        let override_value = p("value")
            .filter(|s| !s.is_empty())
            .map(|s| parse_float(s).unwrap_or(f64::NAN));
        let uptime = match override_value {
            Some(u) => u,
            None => window_uptime(&state.db, id, window(&duration)?).await?,
        };
        let default_label = format!(
            "Uptime ({}{})",
            duration_number(&duration),
            p("labelSuffix").unwrap_or("h")
        );
        let clean_uptime = to_precision4(uptime * 100.0);
        v.color = Some(p("color").map_or_else(|| percentage_to_color(uptime), Into::into));
        v.label_color = Some(p("labelColor").unwrap_or("").into());
        v.label = filter_and_join(&[p("labelPrefix"), Some(p("label").unwrap_or(&default_label))]);
        v.message = filter_and_join(&[
            p("prefix"),
            Some(&clean_uptime),
            Some(p("suffix").unwrap_or("%")),
        ]);
    }
    svg_response(&v, true)
}

/// `parseInt(value)` as badge text: truncated; NaN and 0 are falsy, so `filterAndJoin` drops them upstream.
fn ping_text(v: Option<f64>) -> String {
    match v.map(f64::trunc) {
        Some(x) if x.is_finite() && x != 0.0 => format!("{x}"),
        _ => String::new(),
    }
}

pub async fn ping(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    Query(q): Params,
) -> Result<Response, Fail> {
    let p = |k| param(&q, k);
    let style = p("style").unwrap_or(DEFAULT_STYLE);
    let id = monitor_id(&path)?;
    let duration = duration_param(&path);
    let mut v = Values::na(style);
    if is_monitor_public(&state.db, id).await? {
        let avg = window_ping(&state.db, id, window(&duration)?).await?;
        let value = p("value")
            .filter(|s| !s.is_empty())
            .map(parse_float)
            .unwrap_or(avg);
        let default_label = format!(
            "Avg. Ping ({}{})",
            duration_number(&duration),
            p("labelSuffix").unwrap_or("h")
        );
        let ping = ping_text(value);
        v.color = Some(p("color").unwrap_or(PING_COLOR).into());
        v.label_color = Some(p("labelColor").unwrap_or("").into());
        v.label = filter_and_join(&[p("labelPrefix"), Some(p("label").unwrap_or(&default_label))]);
        v.message = filter_and_join(&[p("prefix"), Some(&ping), Some(p("suffix").unwrap_or("ms"))]);
    }
    svg_response(&v, true)
}

pub async fn avg_response(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    Query(q): Params,
) -> Result<Response, Fail> {
    let p = |k| param(&q, k);
    let style = p("style").unwrap_or(DEFAULT_STYLE);
    let id = monitor_id(&path)?;
    // upstream: `Math.min(parseInt(duration), 720)`; NaN or a negative number fails in getDataByDuration.
    let hours = match path.get("duration") {
        None => Ok(24),
        Some(d) => match parse_int(d) {
            Some(h) if h >= 0 => Ok(h.min(720)),
            Some(h) => Err(format!("Invalid duration: {h}h")),
            None => Err("Invalid duration: NaNh".to_string()),
        },
    };
    let mut v = Values::na(style);
    let public = is_monitor_public(&state.db, id).await?;
    let hours = if public { hours.map_err(Fail)? } else { 24 };
    let avg = if public {
        ruptime_engine::uptime::avg_ping(&state.db, id, hours.max(1))
            .await?
            .filter(|a| *a != 0.0)
    } else {
        None
    };
    if let Some(avg) = avg {
        let value = p("value")
            .filter(|s| !s.is_empty())
            .map(parse_float)
            .unwrap_or(Some(avg));
        let default_label = format!("Avg. Response ({hours}h)");
        let ping = ping_text(value);
        v.color = Some(p("color").unwrap_or(PING_COLOR).into());
        v.label_color = Some(p("labelColor").unwrap_or("").into());
        v.label = filter_and_join(&[
            p("labelPrefix"),
            Some(p("label").unwrap_or(&default_label)),
            p("labelSuffix"),
        ]);
        v.message = filter_and_join(&[p("prefix"), Some(&ping), Some(p("suffix").unwrap_or("ms"))]);
    }
    svg_response(&v, true)
}

pub async fn cert_exp(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    Query(q): Params,
) -> Result<Response, Fail> {
    let p = |k| param(&q, k);
    let style = p("style").unwrap_or(DEFAULT_STYLE);
    let date = p("date").filter(|d| !d.is_empty());
    let id = monitor_id(&path)?;
    let mut v = Values::na(style);
    if is_monitor_public(&state.db, id).await? {
        match tls_info(&state.db, id).await? {
            None => v.message = "No/Bad Cert".into(),
            Some(tls) if !tls.valid => {
                v.message = "Bad Cert".into();
                v.color = Some(p("downColor").unwrap_or(DOWN_COLOR).into());
            }
            Some(tls) => {
                let days = match p("value").filter(|s| !s.is_empty()) {
                    Some(s) => parse_float(s).map(f64::trunc),
                    None => tls.days_remaining.map(|d| d as f64),
                };
                let num = |k, d: f64| p(k).and_then(parse_float).unwrap_or(d);
                let (warn_days, down_days) = (num("warnDays", 14.0), num("downDays", 7.0));
                // NaN compares false like in JavaScript, so a missing value ends up as "down".
                let d = days.unwrap_or(f64::NAN);
                let color = if d > warn_days {
                    p("upColor").unwrap_or(UP_COLOR)
                } else if d > down_days {
                    p("warnColor").unwrap_or(WARN_COLOR)
                } else {
                    p("downColor").unwrap_or(DOWN_COLOR)
                };
                let value = if date.is_some() {
                    tls.valid_to
                        .map(|t| t.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
                        .unwrap_or_default()
                } else {
                    ping_text(days)
                };
                let suffix = p("suffix").unwrap_or(if date.is_some() { "" } else { " days" });
                v.color = Some(color.into());
                v.label_color = Some(p("labelColor").unwrap_or("").into());
                v.label = filter_and_join(&[
                    p("labelPrefix"),
                    Some(p("label").unwrap_or("Cert Exp.")),
                    p("labelSuffix"),
                ]);
                v.message = filter_and_join(&[p("prefix"), Some(&value), Some(suffix)]);
            }
        }
    }
    svg_response(&v, true)
}

pub async fn response(
    State(state): State<AppState>,
    Path(path): Path<HashMap<String, String>>,
    Query(q): Params,
) -> Result<Response, Fail> {
    let p = |k| param(&q, k);
    let style = p("style").unwrap_or(DEFAULT_STYLE);
    let id = monitor_id(&path)?;
    let mut v = Values::na(style);
    if is_monitor_public(&state.db, id).await? {
        // `!heartbeat.ping`: no beat, no ping and 0 ms all give "N/A".
        let last_ping = latest_heartbeat(&state.db, id)
            .await?
            .and_then(|b| b.ping)
            .filter(|p| *p != 0.0);
        if let Some(last) = last_ping {
            let value = p("value")
                .filter(|s| !s.is_empty())
                .map(parse_float)
                .unwrap_or(Some(last));
            let ping = ping_text(value);
            v.color = Some(p("color").unwrap_or(PING_COLOR).into());
            v.label_color = Some(p("labelColor").unwrap_or("").into());
            v.label = filter_and_join(&[
                p("labelPrefix"),
                Some(p("label").unwrap_or("Response")),
                p("labelSuffix"),
            ]);
            v.message =
                filter_and_join(&[p("prefix"), Some(&ping), Some(p("suffix").unwrap_or("ms"))]);
        }
    }
    svg_response(&v, true)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        let msg = |d| window(d).map_err(|f| f.0);
        assert_eq!(msg("24h"), Ok(Window::Hours(24)));
        assert_eq!(msg("720h"), Ok(Window::Hours(720)));
        assert_eq!(msg("90m"), Ok(Window::Minutes(90)));
        assert_eq!(msg("30d"), Ok(Window::Days(30)));
        assert_eq!(msg("2w"), Ok(Window::Days(14)));
        assert_eq!(msg("12M"), Ok(Window::Days(360)));
        assert_eq!(msg("1y"), Ok(Window::Days(365)));
        let err = |d, text: &str| assert_eq!(msg(d), Err(text.to_string()), "{d}");
        err("721h", "The maximum number of hours is 720");
        err("1441m", "The maximum number of minutes is 1440");
        err("366d", "The maximum number of days is 365");
        err("2y", "The maximum number of days is 365");
        err("9223372036854775807d", "The maximum number of days is 365");
        err(
            "99999999999999999999h",
            "The maximum number of hours is 720",
        );
        err("h", "Invalid duration: h");
        err("-1h", "Invalid duration: -1h");
        err("5x", "Unsupported unit (x) for badge duration 5x");
        assert_eq!(duration_number("7d"), "7");
        let path = HashMap::from([("duration".to_string(), "48".to_string())]);
        assert_eq!(duration_param(&path), "48h");
    }

    #[test]
    fn ping_texts() {
        assert_eq!(ping_text(Some(12.9)), "12");
        assert_eq!(ping_text(Some(0.4)), "");
        assert_eq!(ping_text(None), "");
    }
}
