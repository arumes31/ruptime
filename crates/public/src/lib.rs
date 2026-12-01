//! Public routes: status pages, push, badges, metrics, RSS. OWNER: public agent.
//! Paths, query parameters, status codes and bodies follow upstream (ADR-006); see port/research/compat-routes.md.
mod badge;
mod badges;
mod metrics;
mod push;
mod status_page;

use axum::Json;
use axum::Router;
use axum::extract::Query;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{any, get};
use ruptime_core::{Heartbeat, Status};
use ruptime_state::AppState;
use sqlx::postgres::PgRow;
use sqlx::{PgPool, Row};

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/entry", get(status_page::entry))
        .route("/api/entry-page", get(status_page::entry_page))
        .route("/api/status-page/{slug}", get(status_page::page))
        .route(
            "/api/status-page/heartbeat/{slug}",
            get(status_page::heartbeats),
        )
        .route("/api/status-page/{slug}/badge", get(status_page::badge))
        .route(
            "/api/status-page/{slug}/manifest.json",
            get(status_page::manifest),
        )
        .route("/status/{slug}/rss", get(status_page::rss))
        .route("/api/push/{token}", any(push::push))
        .route("/api/badge/{id}/status", get(badges::status))
        .route("/api/badge/{id}/uptime", get(badges::uptime))
        .route("/api/badge/{id}/uptime/{duration}", get(badges::uptime))
        .route("/api/badge/{id}/ping", get(badges::ping))
        .route("/api/badge/{id}/ping/{duration}", get(badges::ping))
        .route("/api/badge/{id}/avg-response", get(badges::avg_response))
        .route(
            "/api/badge/{id}/avg-response/{duration}",
            get(badges::avg_response),
        )
        .route("/api/badge/{id}/cert-exp", get(badges::cert_exp))
        .route("/api/badge/{id}/response", get(badges::response))
        .route("/metrics", get(metrics::metrics))
        .route("/robots.txt", get(robots))
}

/// Query string as ordered pairs: repeated keys keep the first value, like upstream's query parser.
type Params = Query<Vec<(String, String)>>;

fn param<'a>(params: &'a [(String, String)], key: &str) -> Option<&'a str> {
    params
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

const INTERNAL_ERROR: &str = "Internal server error";

/// upstream `sendHttpError`: `{status:"fail", msg}`, 404 when the message says "not found", else 403.
#[derive(Debug)]
struct Fail(String);

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        let code = if self.0.to_lowercase().contains("not found") {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::FORBIDDEN
        };
        (
            code,
            Json(serde_json::json!({ "status": "fail", "msg": self.0 })),
        )
            .into_response()
    }
}

impl<E: Into<anyhow::Error>> From<E> for Fail {
    fn from(e: E) -> Self {
        let e = e.into();
        // Internal errors (database, engine) are logged, never shown to anonymous callers.
        tracing::error!("public route error: {e:#}");
        Fail(INTERNAL_ERROR.into())
    }
}

async fn setting_is_true(db: &PgPool, key: &str) -> sqlx::Result<bool> {
    Ok(ruptime_state::get_setting(db, key).await? == Some(serde_json::Value::Bool(true)))
}

fn heartbeat_from_row(r: &PgRow) -> sqlx::Result<Heartbeat> {
    let status: i16 = r.try_get("status")?;
    Ok(Heartbeat {
        id: r.try_get("id")?,
        monitor_id: r.try_get("monitor_id")?,
        status: Status::try_from(status).map_err(|e| sqlx::Error::Decode(e.into()))?,
        msg: r.try_get("msg")?,
        time: r.try_get("time")?,
        ping: r.try_get("ping")?,
        duration: r.try_get("duration")?,
        important: r.try_get("important")?,
        retries: r.try_get("retries")?,
        down_count: r.try_get("down_count")?,
    })
}

async fn latest_heartbeat(db: &PgPool, monitor_id: i64) -> sqlx::Result<Option<Heartbeat>> {
    sqlx::query(
        "SELECT id, monitor_id, status, msg, time, ping, duration, important, retries, down_count
         FROM heartbeats WHERE monitor_id = $1 ORDER BY time DESC, id DESC LIMIT 1",
    )
    .bind(monitor_id)
    .fetch_optional(db)
    .await?
    .as_ref()
    .map(heartbeat_from_row)
    .transpose()
}

/// Latest TLS info written by ruptime-engine (table `monitor_tls_info`, upstream `monitor_tls_info`).
struct TlsInfo {
    valid: bool,
    valid_to: Option<chrono::DateTime<chrono::Utc>>,
    days_remaining: Option<i64>,
}

async fn tls_info(db: &PgPool, monitor_id: i64) -> sqlx::Result<Option<TlsInfo>> {
    let row = sqlx::query(
        "SELECT valid, valid_to, days_remaining FROM monitor_tls_info WHERE monitor_id = $1",
    )
    .bind(monitor_id)
    .fetch_optional(db)
    .await?;
    row.map(|r| {
        Ok(TlsInfo {
            valid: r.try_get("valid")?,
            valid_to: r.try_get("valid_to")?,
            days_remaining: r.try_get("days_remaining")?,
        })
    })
    .transpose()
}

/// JavaScript `parseFloat`: the longest numeric prefix (after leading whitespace), `None` for NaN.
fn parse_float(s: &str) -> Option<f64> {
    let s = s.trim_start();
    let b = s.as_bytes();
    let digits = |mut i: usize| {
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        i
    };
    let mut end = usize::from(matches!(b.first(), Some(b'+' | b'-')));
    let int_end = digits(end);
    let mut has_digits = int_end > end;
    end = int_end;
    if b.get(end) == Some(&b'.') {
        let frac_end = digits(end + 1);
        has_digits |= frac_end > end + 1;
        end = frac_end;
    }
    if !has_digits {
        // `parseFloat` also reads a (signed) "Infinity" prefix.
        let sign = if b.first() == Some(&b'-') { -1.0 } else { 1.0 };
        return s[usize::from(matches!(b.first(), Some(b'+' | b'-')))..]
            .starts_with("Infinity")
            .then_some(sign * f64::INFINITY);
    }
    if matches!(b.get(end), Some(b'e' | b'E')) {
        let sign = usize::from(matches!(b.get(end + 1), Some(b'+' | b'-')));
        let exp_end = digits(end + 1 + sign);
        if exp_end > end + 1 + sign {
            end = exp_end;
        }
    }
    s[..end].parse().ok()
}

/// JavaScript `parseInt(s, 10)`.
fn parse_int(s: &str) -> Option<i64> {
    let s = s.trim_start();
    let sign_len = usize::from(s.starts_with(['+', '-']));
    let digits = s[sign_len..].bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    // JS parseInt never overflows; saturate so huge inputs clamp instead of becoming NaN.
    let n = &s[..sign_len + digits];
    Some(n.parse().unwrap_or(if n.starts_with('-') {
        i64::MIN
    } else {
        i64::MAX
    }))
}

/// Upstream: `Disallow: /` unless the searchEngineIndex setting is true.
async fn robots(
    axum::extract::State(state): axum::extract::State<AppState>,
) -> impl axum::response::IntoResponse {
    let allow = ruptime_state::get_setting(&state.db, "searchEngineIndex")
        .await
        .ok()
        .flatten()
        == Some(serde_json::Value::Bool(true));
    let txt = if allow {
        "User-agent: *
Disallow:"
    } else {
        "User-agent: *
Disallow: /"
    };
    ([(axum::http::header::CONTENT_TYPE, "text/plain")], txt)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn js_number_parsing() {
        assert_eq!(parse_float("1.8"), Some(1.8));
        assert_eq!(parse_float(" 12abc"), Some(12.0));
        assert_eq!(parse_float("-.5e2x"), Some(-50.0));
        assert_eq!(parse_float("1e"), Some(1.0));
        assert_eq!(parse_float("abc"), None);
        assert_eq!(parse_float("."), None);
        assert_eq!(parse_float("-Infinityx"), Some(f64::NEG_INFINITY));
        assert_eq!(parse_int("12abc"), Some(12));
        assert_eq!(parse_int("-3"), Some(-3));
        assert_eq!(parse_int("x1"), None);
        assert_eq!(parse_int("99999999999999999999h"), Some(i64::MAX));
    }
}
