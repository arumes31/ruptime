//! GET /metrics: Prometheus text format with upstream's metric names, help texts and labels (server/prometheus.js).
//! Upstream keeps prom-client gauges in memory and updates them on every beat; here the values are read from the
//! database per scrape (latest beat, monitor_tls_info, ruptime-engine uptime). Node process / HTTP metrics are omitted.
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::http::request::Parts;
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use base64::Engine;
use ruptime_state::AppState;
use sqlx::{PgPool, Row};

use crate::badge::js_num;
use crate::{Fail, recent_heartbeats, setting_is_true, tls_infos};

const CONTENT_TYPE: &str = "text/plain; version=0.0.4; charset=utf-8";

pub async fn metrics(State(state): State<AppState>, mut parts: Parts) -> Result<Response, Fail> {
    if !setting_is_true(&state.db, "prometheusApiEnabled").await? {
        return Ok((StatusCode::NOT_FOUND, "Not Found").into_response());
    }
    if !setting_is_true(&state.db, "disableAuth").await? {
        // Same client address as the login limiter (X-Forwarded-For only with trustProxy).
        let ip = ruptime_auth::limit_key(&ruptime_auth::client_ip(&state, &mut parts).await);
        // Count the attempt before checking so concurrent bad logins cannot overshoot the limit.
        let window = FAILED_AUTH.try_attempt(&ip, Instant::now());
        let ok = match window {
            Some(w) => authorized(&state.db, &parts.headers).await.then_some(w),
            None => None,
        };
        if let Some(w) = ok {
            FAILED_AUTH.succeeded(&ip, w);
        } else {
            return Ok((
                StatusCode::UNAUTHORIZED,
                [(header::WWW_AUTHENTICATE, "Basic")],
            )
                .into_response());
        }
    }
    Ok((
        [(header::CONTENT_TYPE, CONTENT_TYPE)],
        render(&state.db).await?,
    )
        .into_response())
}

/// Failed Basic-auth attempts per client IP: at most 60 a minute (upstream `apiRateLimiter`), so bad
/// attempts cannot keep the argon2 check busy. Over the limit the request gets 401 without a check.
/// The `Instant` is the last pruning of expired windows.
struct FailedAuth(Mutex<(Attempts, Instant)>);

/// Per IP: window start and attempts counted in it.
type Attempts = HashMap<String, (Instant, u32)>;

const MAX_FAILURES: u32 = 60;
const WINDOW: Duration = Duration::from_secs(60);

static FAILED_AUTH: LazyLock<FailedAuth> = LazyLock::new(FailedAuth::new);

impl FailedAuth {
    fn new() -> Self {
        FailedAuth(Mutex::new((HashMap::new(), Instant::now())))
    }

    /// Records an attempt and returns its window start; `None` when the IP is at the limit (nothing recorded).
    fn try_attempt(&self, ip: &str, now: Instant) -> Option<Instant> {
        let mut guard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let (map, pruned) = &mut *guard;
        // Expired windows go once per window: an entry is scanned at most twice, so O(1) amortised.
        if now.duration_since(*pruned) >= WINDOW {
            map.retain(|_, (start, _)| now.duration_since(*start) < WINDOW);
            *pruned = now;
        }
        let entry = map.entry(ip.to_string()).or_insert((now, 0));
        if now.duration_since(entry.0) >= WINDOW {
            *entry = (now, 0);
        }
        if entry.1 >= MAX_FAILURES {
            return None;
        }
        entry.1 += 1;
        Some(entry.0)
    }

    /// A successful login does not count against the limit; only the window that counted it is refunded.
    fn succeeded(&self, ip: &str, window: Instant) {
        let mut guard = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(entry) = guard.0.get_mut(ip).filter(|e| e.0 == window) {
            entry.1 = entry.1.saturating_sub(1);
        }
    }
}

/// HTTP Basic auth (upstream `apiAuth`): user name + password of the dashboard user while the setting
/// `apiKeysEnabled` is not true; once it is, the password is an API key and the user name is ignored.
async fn authorized(db: &PgPool, headers: &HeaderMap) -> bool {
    let Some(encoded) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim_start().split_once(' '))
        .filter(|(scheme, _)| scheme.eq_ignore_ascii_case("basic"))
        .map(|(_, creds)| creds)
    else {
        return false;
    };
    let Ok(decoded) = base64::engine::general_purpose::STANDARD.decode(encoded.trim()) else {
        return false;
    };
    let Ok(decoded) = String::from_utf8(decoded) else {
        return false;
    };
    let Some((user, password)) = decoded.split_once(':') else {
        return false;
    };
    match setting_is_true(db, "apiKeysEnabled").await {
        Ok(true) => ruptime_auth::verify_key(db, password)
            .await
            .is_some_and(|k| k.can("rest_read")),
        Ok(false) => ruptime_auth::verify_password(db, user, password)
            .await
            .unwrap_or_else(|e| {
                tracing::error!("metrics auth failed: {e:#}");
                false
            }),
        Err(e) => {
            tracing::error!("metrics auth failed: {e:#}");
            false
        }
    }
}

/// upstream `Prometheus.sanitizeForPrometheus`.
fn sanitize(text: &str) -> String {
    let s: String = text
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect();
    s.trim_start_matches(|c: char| c.is_ascii_digit())
        .to_string()
}

const RESERVED: [&str; 7] = [
    "monitor_id",
    "monitor_name",
    "monitor_type",
    "monitor_url",
    "monitor_hostname",
    "monitor_port",
    "window",
];

/// upstream `mapTagsToLabels`: sanitized tag names (case-insensitively sorted) -> sorted, comma-joined values.
fn tag_labels(tags: &[(String, String)]) -> Vec<(String, String)> {
    let mut map: Vec<(String, Vec<String>)> = vec![];
    for (name, value) in tags {
        let name = sanitize(name);
        // Built-in labels overwrite same-named tags upstream (object spread); a label must appear only once.
        if name.is_empty() || RESERVED.contains(&name.as_str()) {
            continue;
        }
        let idx = match map.iter().position(|(n, _)| *n == name) {
            Some(i) => i,
            None => {
                map.push((name, vec![]));
                map.len() - 1
            }
        };
        let value = sanitize(value);
        if !value.is_empty() {
            map[idx].1.push(value);
        }
    }
    map.sort_by_key(|(n, _)| n.to_lowercase());
    map.into_iter()
        .map(|(n, mut v)| {
            v.sort();
            (n, v.join(","))
        })
        .collect()
}

fn escape_label(v: &str) -> String {
    v.replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('"', "\\\"")
}

fn series(
    name: &str,
    labels: &[(String, String)],
    extra: Option<(&str, &str)>,
    value: f64,
) -> String {
    let mut parts: Vec<String> = labels
        .iter()
        .map(|(k, v)| format!("{k}=\"{}\"", escape_label(v)))
        .collect();
    if let Some((k, v)) = extra {
        parts.push(format!("{k}=\"{v}\""));
    }
    format!("{name}{{{}}} {}\n", parts.join(","), js_num(value))
}

#[derive(Default)]
struct Metric {
    name: &'static str,
    help: &'static str,
    lines: String,
}

async fn render(db: &PgPool) -> anyhow::Result<String> {
    let mut cert_days = Metric {
        name: "monitor_cert_days_remaining",
        help: "The number of days remaining until the certificate expires",
        ..Default::default()
    };
    let mut cert_valid = Metric {
        name: "monitor_cert_is_valid",
        help: "Is the certificate still valid? (1 = Yes, 0= No)",
        ..Default::default()
    };
    let mut uptime_ratio = Metric {
        name: "monitor_uptime_ratio",
        help: "Uptime ratio calculated over sliding window specified by the 'window' label. (0.0 - 1.0)",
        ..Default::default()
    };
    let mut response_seconds = Metric {
        name: "monitor_response_time_seconds",
        help: "Average response time in seconds calculated over sliding window specified by the 'window' label",
        ..Default::default()
    };
    let mut response_time = Metric {
        name: "monitor_response_time",
        help: "Monitor Response Time (ms)",
        ..Default::default()
    };
    let mut status = Metric {
        name: "monitor_status",
        help: "Monitor Status (1 = UP, 0= DOWN, 2= PENDING, 3= MAINTENANCE)",
        ..Default::default()
    };

    let monitors = sqlx::query(
        "SELECT id, name, type, url, hostname, port FROM monitors WHERE active ORDER BY id",
    )
    .fetch_all(db)
    .await?;
    let ids: Vec<i64> = monitors
        .iter()
        .map(|m| m.try_get("id"))
        .collect::<sqlx::Result<_>>()?;
    let beats = recent_heartbeats(db, &ids, 1).await?;
    // Series exist once a monitor has beaten, like upstream's per-beat gauge updates.
    let ids: Vec<i64> = ids
        .into_iter()
        .filter(|id| beats.contains_key(id))
        .collect();
    let mut tags: HashMap<i64, Vec<(String, String)>> = HashMap::new();
    for r in sqlx::query(
        "SELECT mt.monitor_id, t.name, mt.value FROM monitor_tags mt JOIN tags t ON t.id = mt.tag_id WHERE mt.monitor_id = ANY($1) ORDER BY mt.id",
    )
    .bind(&ids)
    .fetch_all(db)
    .await?
    {
        tags.entry(r.try_get("monitor_id")?)
            .or_default()
            .push((r.try_get("name")?, r.try_get("value")?));
    }
    let tls = tls_infos(db, &ids).await?;
    let summaries: HashMap<i64, ruptime_engine::uptime::Summary> =
        ruptime_engine::uptime::summary_many(db, &ids)
            .await?
            .into_iter()
            .map(|s| (s.uptime.monitor_id, s))
            .collect();
    for m in &monitors {
        let id: i64 = m.try_get("id")?;
        let (Some(beat), Some(summary)) =
            (beats.get(&id).and_then(|b| b.last()), summaries.get(&id))
        else {
            continue;
        };
        // prom-client prints a null label value as "null".
        let opt = |v: Option<String>| v.unwrap_or_else(|| "null".into());
        let mut labels = tag_labels(tags.get(&id).map_or(&[][..], Vec::as_slice));
        labels.extend([
            ("monitor_id".to_string(), id.to_string()),
            ("monitor_name".into(), m.try_get("name")?),
            ("monitor_type".into(), m.try_get("type")?),
            (
                "monitor_url".into(),
                opt(m
                    .try_get::<Option<String>, _>("url")?
                    .map(|u| ruptime_plugin::notify_util::redact_url(&u))),
            ),
            ("monitor_hostname".into(), opt(m.try_get("hostname")?)),
            (
                "monitor_port".into(),
                opt(m.try_get::<Option<i32>, _>("port")?.map(|p| p.to_string())),
            ),
        ]);

        if let Some(tls) = tls.get(&id) {
            cert_valid.lines += &series(
                cert_valid.name,
                &labels,
                None,
                if tls.valid { 1.0 } else { 0.0 },
            );
            if let Some(days) = tls.days_remaining {
                cert_days.lines += &series(cert_days.name, &labels, None, days as f64);
            }
        }

        // upstream get30Day / get1Year: daily buckets.
        for (window, ping) in [
            ("1d", summary.uptime.avg_ping_24h),
            ("30d", summary.avg_ping_30d),
            ("365d", summary.avg_ping_1y),
        ] {
            response_seconds.lines += &series(
                response_seconds.name,
                &labels,
                Some(("window", window)),
                ping.unwrap_or(0.0) / 1000.0,
            );
        }
        for (window, ratio) in [
            ("1d", summary.uptime.uptime_24h),
            ("30d", summary.uptime.uptime_30d),
            ("365d", summary.uptime.uptime_1y),
        ] {
            uptime_ratio.lines +=
                &series(uptime_ratio.name, &labels, Some(("window", window)), ratio);
        }
        status.lines += &series(
            status.name,
            &labels,
            None,
            f64::from(i16::from(beat.status)),
        );
        response_time.lines +=
            &series(response_time.name, &labels, None, beat.ping.unwrap_or(-1.0));
    }

    // Registration order of upstream's gauges.
    let all = [
        cert_days,
        cert_valid,
        uptime_ratio,
        response_seconds,
        response_time,
        status,
    ];
    Ok(all
        .iter()
        .map(|m| {
            format!(
                "# HELP {} {}\n# TYPE {} gauge\n{}",
                m.name, m.help, m.name, m.lines
            )
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_auth_limit() {
        let limiter = FailedAuth::new();
        let ip = "10.0.0.1";
        let t0 = Instant::now();
        for _ in 0..MAX_FAILURES {
            assert_eq!(limiter.try_attempt(ip, t0), Some(t0));
        }
        assert_eq!(limiter.try_attempt(ip, t0), None);
        limiter.succeeded(ip, t0);
        assert!(limiter.try_attempt(ip, t0).is_some());
        assert!(limiter.try_attempt(ip, t0).is_none());
        assert!(limiter.try_attempt("10.0.0.2", t0).is_some());
        let len = || limiter.0.lock().map(|g| g.0.len()).unwrap_or_default();
        assert_eq!(len(), 2);
        let t1 = t0 + WINDOW;
        assert_eq!(limiter.try_attempt(ip, t1), Some(t1));
        // A window later the expired entry of 10.0.0.2 is pruned.
        assert_eq!(len(), 1);
        // A late success from the old window must not refund the new one.
        limiter.succeeded(ip, t0);
        for _ in 1..MAX_FAILURES {
            assert!(limiter.try_attempt(ip, t1).is_some());
        }
        assert!(limiter.try_attempt(ip, t1).is_none());
    }

    #[test]
    fn sanitize_like_upstream() {
        assert_eq!(sanitize("hello world!"), "helloworld");
        assert_eq!(sanitize("123abc"), "abc");
        assert_eq!(sanitize("_abc_123"), "_abc_123");
        assert_eq!(sanitize("!!!"), "");
        assert_eq!(sanitize("a-b.c"), "abc");
    }

    #[test]
    fn tags_to_labels() {
        let t = |n: &str, v: &str| (n.to_string(), v.to_string());
        assert_eq!(
            tag_labels(&[t("env", "prod"), t("env", "dev")]),
            vec![t("env", "dev,prod")]
        );
        assert_eq!(tag_labels(&[t("!!!", "x")]), vec![]);
        assert_eq!(
            tag_labels(&[t("monitor_id", "x"), t("window", "y")]),
            vec![]
        );
        // upstream test-prometheus-labels.ts
        assert_eq!(
            tag_labels(&[t("env", "prod"), t("team name", "data ops")]),
            vec![t("env", "prod"), t("teamname", "dataops")]
        );
        assert_eq!(tag_labels(&[t("env", "")]), vec![t("env", "")]);
        let keys: Vec<String> = tag_labels(&[t("zone", "a"), t("Env", "b")])
            .into_iter()
            .map(|(k, _)| k)
            .collect();
        assert_eq!(keys, ["Env", "zone"]);
    }

    #[test]
    fn series_matches_prom_client() {
        let labels = vec![
            ("monitor_id".to_string(), "1".to_string()),
            ("monitor_name".into(), "My \"Site\" \\x\nnl".into()),
        ];
        assert_eq!(
            series("monitor_status", &labels, None, 1.0),
            "monitor_status{monitor_id=\"1\",monitor_name=\"My \\\"Site\\\" \\\\x\\nnl\"} 1\n"
        );
        assert_eq!(
            series("m", &labels[..1], Some(("window", "1d")), 1e-7),
            "m{monitor_id=\"1\",window=\"1d\"} 1e-7\n"
        );
    }
}
