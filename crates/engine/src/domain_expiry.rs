//! Domain expiry monitoring via RDAP (upstream `server/model/domain_expiry.js`): IANA bootstrap
//! lookup, per-domain expiry cache in `domain_expiry`, threshold notifications deduplicated in
//! `notification_sent_history` like certificate expiry.
use std::collections::BTreeMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use ruptime_core::Monitor;
use ruptime_state::AppState;
use serde_json::{Value, json};
use tokio::sync::Mutex;

/// IANA RDAP bootstrap file for DNS registrations.
pub const IANA_RDAP_DNS: &str = "https://data.iana.org/rdap/dns.json";
/// Bundled copy of the bootstrap file (upstream `extra/rdap-dns.json`), used while IANA is unreachable.
const OFFLINE_RDAP_DNS: &str = include_str!("rdap-dns.json");
const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
/// `notification_sent_history.type` for domain expiry.
const KIND: &str = "domain";

/// Upstream `TYPES_WITH_DOMAIN_EXPIRY_SUPPORT_VIA_FIELD`: monitor type -> field holding the target.
const SUPPORTED: &[(&str, &str)] = &[
    ("http", "url"),
    ("keyword", "url"),
    ("json-query", "url"),
    ("real-browser", "url"),
    ("websocket-upgrade", "url"),
    ("port", "hostname"),
    ("ping", "hostname"),
    ("grpc-keyword", "grpcUrl"),
    ("dns", "hostname"),
    ("smtp", "hostname"),
    ("snmp", "hostname"),
    ("gamedig", "hostname"),
    ("steam", "hostname"),
    ("mqtt", "hostname"),
    ("radius", "hostname"),
    ("tailscale-ping", "hostname"),
    ("sip-options", "hostname"),
];

pub const UNSUPPORTED_TYPE: &str = "domain_expiry_unsupported_monitor_type";
pub const MISSING_TARGET: &str = "domain_expiry_unsupported_missing_target";
pub const NOT_ICANN: &str = "domain_expiry_unsupported_is_icann";
pub const NO_RDAP: &str = "domain_expiry_unsupported_unsupported_tld_no_rdap_endpoint";

/// Why a monitor cannot use domain expiry: an i18n key plus its placeholders (upstream TranslatableError).
#[derive(Debug, PartialEq)]
pub struct Unsupported {
    pub key: &'static str,
    pub meta: Value,
}

impl std::fmt::Display for Unsupported {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.key)
    }
}

impl std::error::Error for Unsupported {}

fn unsupported(key: &'static str, meta: Value) -> Unsupported {
    Unsupported { key, meta }
}

#[derive(Debug, PartialEq)]
pub struct Support {
    /// Registrable domain, e.g. "example.co.uk".
    pub domain: String,
    /// Last label of the public suffix, e.g. "uk".
    pub tld: String,
    /// RDAP base URL serving the TLD.
    pub rdap: String,
}

/// The per-monitor option, stored in the monitor config like upstream's `domainExpiryNotification` column.
pub fn enabled(monitor: &Monitor) -> bool {
    monitor
        .config
        .get("domainExpiryNotification")
        .and_then(Value::as_bool)
        == Some(true)
}

/// Lowercase host of a URL or `host[:port][/path]` target.
fn host_of(target: &str) -> Option<String> {
    let t = target.trim();
    let host = if t.contains("://") {
        url::Url::parse(t).ok()?.host_str()?.to_string()
    } else {
        let t = t.split(['/', '?', '#']).next()?;
        if t.parse::<IpAddr>().is_ok() {
            t.to_string()
        } else {
            // IDNA to ASCII (punycode), as URL hosts already are; the bootstrap lists TLDs as xn--.
            let h = t.split(':').next()?;
            match url::Host::parse(h) {
                Ok(url::Host::Domain(d)) => d,
                Ok(other) => other.to_string(),
                Err(_) => h.to_string(),
            }
        }
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    (!host.is_empty()).then_some(host)
}

/// The registrable domain of the monitor's target, if its type has one.
pub fn domain_of(monitor: &Monitor) -> Option<String> {
    parse_target(monitor).ok().map(|(d, _)| d)
}

/// Registrable domain and ICANN public suffix of the monitor's target (upstream `checkSupport`
/// without the RDAP lookup). Private PSL entries are skipped, as tldts does by default.
fn parse_target(monitor: &Monitor) -> Result<(String, String), Unsupported> {
    let field = SUPPORTED
        .iter()
        .find(|(kind, _)| *kind == monitor.kind)
        .map(|(_, field)| *field)
        .ok_or_else(|| unsupported(UNSUPPORTED_TYPE, json!({})))?;
    let target = match field {
        "url" => monitor.url.as_deref(),
        "hostname" => monitor.hostname.as_deref(),
        _ => monitor.config.get(field).and_then(Value::as_str),
    };
    let host = target
        .and_then(host_of)
        .ok_or_else(|| unsupported(MISSING_TARGET, json!({})))?;
    let not_icann = |domain: &str, suffix: Option<&str>| {
        unsupported(NOT_ICANN, json!({"domain": domain, "publicSuffix": suffix}))
    };
    if host.parse::<IpAddr>().is_ok() || host.starts_with('[') {
        return Err(not_icann(&host, None));
    }
    let mut suffix = psl::suffix(host.as_bytes()).ok_or_else(|| not_icann(&host, None))?;
    while suffix.typ() == Some(psl::Type::Private) {
        let bytes = suffix.as_bytes();
        let parent = bytes
            .iter()
            .position(|b| *b == b'.')
            .and_then(|i| bytes.get(i + 1..))
            .ok_or_else(|| not_icann(&host, None))?;
        suffix = psl::suffix(parent).ok_or_else(|| not_icann(&host, None))?;
    }
    let suffix_str = std::str::from_utf8(suffix.as_bytes())
        .map_err(|_| not_icann(&host, None))?
        .to_string();
    let domain = host
        .strip_suffix(&suffix_str)
        .and_then(|rest| rest.strip_suffix('.'))
        .and_then(|rest| rest.rsplit('.').next())
        .filter(|label| !label.is_empty())
        .map(|label| format!("{label}.{suffix_str}"));
    if suffix.typ() != Some(psl::Type::Icann) {
        return Err(not_icann(
            domain.as_deref().unwrap_or(&host),
            Some(&suffix_str),
        ));
    }
    let domain = domain.ok_or_else(|| unsupported(MISSING_TARGET, json!({})))?;
    Ok((domain, suffix_str))
}

/// Cached expiry date and whole days left for the monitor's domain (upstream `sendDomainInfo` for the Details
/// page): reads the cache only, never RDAP. None when the type or target is unsupported or no expiry is known.
pub async fn cached_info(
    db: &sqlx::PgPool,
    monitor: &Monitor,
) -> anyhow::Result<Option<(DateTime<Utc>, i64)>> {
    let Ok((domain, _)) = parse_target(monitor) else {
        return Ok(None);
    };
    let expiry: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT expiry FROM domain_expiry WHERE domain = $1")
            .bind(domain)
            .fetch_optional(db)
            .await?
            .flatten();
    // dayjs diff "day" truncates toward zero, as num_days does
    Ok(expiry.map(|e| (e, (e - Utc::now()).num_days())))
}

/// First RDAP server listed for the last label of `suffix`.
fn find_server(data: &Value, suffix: &str) -> Option<String> {
    let root = suffix.rsplit('.').next()?;
    data.get("services")?
        .as_array()?
        .iter()
        .find_map(|service| {
            let tlds = service.get(0)?.as_array()?;
            if !tlds.iter().any(|t| t.as_str() == Some(root)) {
                return None;
            }
            service.get(1)?.get(0)?.as_str().map(str::to_string)
        })
}

struct Bootstrap {
    url: String,
    data: Value,
    refresh_at: Instant,
}

static BOOTSTRAP: Mutex<Option<Bootstrap>> = Mutex::const_new(None);

async fn fetch_bootstrap(http: &reqwest::Client, url: &str) -> anyhow::Result<Value> {
    let data: Value = http
        .get(url)
        .timeout(HTTP_TIMEOUT)
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    if !data.get("services").is_some_and(Value::is_array) {
        anyhow::bail!("Invalid RDAP DNS data structure");
    }
    Ok(data)
}

/// RDAP server for `suffix` from the bootstrap file at `url`: cached for a week, retried after a
/// day when the download fails (meanwhile the previous or bundled copy is used).
/// The cache lock is not held during the download; two callers may then both fetch, rarely.
async fn rdap_server(http: &reqwest::Client, url: &str, suffix: &str) -> Option<String> {
    let cached = {
        let cache = BOOTSTRAP.lock().await;
        cache
            .as_ref()
            .filter(|c| c.url == url && Instant::now() < c.refresh_at)
            .map(|c| find_server(&c.data, suffix))
    };
    let server = match cached {
        Some(server) => server,
        None => {
            tracing::info!("Updating RDAP DNS data from {url}");
            let fetched = fetch_bootstrap(http, url).await;
            let mut cache = BOOTSTRAP.lock().await;
            let (data, retry) = match fetched {
                Ok(data) => {
                    let services = data
                        .get("services")
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len);
                    tracing::info!("RDAP DNS data updated, services: {services}");
                    (data, Duration::from_secs(7 * 24 * 3600))
                }
                Err(e) => {
                    tracing::info!("Unable to update RDAP DNS data from source: {e:#}");
                    let previous = cache.take().filter(|c| c.url == url).map(|c| c.data);
                    let data = previous.unwrap_or_else(|| {
                        serde_json::from_str(OFFLINE_RDAP_DNS).unwrap_or(Value::Null)
                    });
                    (data, Duration::from_secs(24 * 3600))
                }
            };
            let server = find_server(&data, suffix);
            *cache = Some(Bootstrap {
                url: url.to_string(),
                data,
                refresh_at: Instant::now() + retry,
            });
            server
        }
    };
    if server.is_none() {
        tracing::debug!("No RDAP server found for TLD {suffix}");
    }
    server
}

/// Upstream `checkSupport` / `checkDomain`: registrable domain and TLD, or why it is unsupported.
/// `bootstrap` is the RDAP bootstrap URL (normally [`IANA_RDAP_DNS`]).
pub async fn check_support(
    http: &reqwest::Client,
    bootstrap: &str,
    monitor: &Monitor,
) -> Result<Support, Unsupported> {
    let (domain, suffix) = parse_target(monitor)?;
    let rdap = rdap_server(http, bootstrap, &suffix)
        .await
        .ok_or_else(|| unsupported(NO_RDAP, json!({"publicSuffix": suffix})))?;
    let tld = suffix.rsplit('.').next().unwrap_or(&suffix).to_string();
    Ok(Support { domain, tld, rdap })
}

/// Date of the first `expiration` event of an RDAP domain response.
fn parse_expiry(rdap: &Value) -> Option<DateTime<Utc>> {
    let event = rdap
        .get("events")?
        .as_array()?
        .iter()
        .find(|e| e.get("eventAction").and_then(Value::as_str) == Some("expiration"))?;
    let date = event.get("eventDate")?.as_str()?;
    DateTime::parse_from_rfc3339(date)
        .ok()
        .map(|d| d.with_timezone(&Utc))
}

async fn lookup_expiry(
    http: &reqwest::Client,
    rdap: &str,
    domain: &str,
) -> anyhow::Result<Option<DateTime<Utc>>> {
    let url = format!("{}/domain/{domain}", rdap.trim_end_matches('/'));
    let res = http.get(&url).timeout(HTTP_TIMEOUT).send().await?;
    if res.status() != reqwest::StatusCode::OK {
        anyhow::bail!("RDAP {url} returned HTTP {}", res.status());
    }
    Ok(parse_expiry(&res.json::<Value>().await?))
}

/// Upstream `checkExpiry`: the cached expiry, refreshed from RDAP at most once a day.
async fn check_expiry(
    state: &AppState,
    support: &Support,
) -> anyhow::Result<Option<DateTime<Utc>>> {
    let cached: Option<Option<DateTime<Utc>>> = sqlx::query_scalar(
        "SELECT expiry FROM domain_expiry WHERE domain = $1 AND last_check > now() - interval '1 day'",
    )
    .bind(&support.domain)
    .fetch_optional(&state.db)
    .await?;
    if let Some(expiry) = cached {
        return Ok(expiry);
    }
    // A failed lookup keeps the last known expiry (and still waits a day before asking again).
    let (expiry, error) = match lookup_expiry(&state.http, &support.rdap, &support.domain).await {
        Ok(expiry) => (expiry, None),
        Err(e) => {
            tracing::warn!("Not able to get expiry date from RDAP: {e:#}");
            (None, Some(format!("{e:#}")))
        }
    };
    let expiry: Option<DateTime<Utc>> = sqlx::query_scalar(
        "INSERT INTO domain_expiry (domain, expiry, last_check, last_error) VALUES ($1, $2, now(), $3)
         ON CONFLICT (domain) DO UPDATE SET expiry = CASE WHEN EXCLUDED.last_error IS NULL
           THEN EXCLUDED.expiry ELSE domain_expiry.expiry END, last_check = EXCLUDED.last_check,
           last_error = EXCLUDED.last_error RETURNING expiry",
    )
    .bind(&support.domain)
    .bind(expiry)
    .bind(error)
    .fetch_one(&state.db)
    .await?;
    Ok(expiry)
}

/// Upstream `sendNotifications`: one notification per check, at the nearest threshold not yet sent.
async fn send_notifications(
    state: &AppState,
    monitor: &Monitor,
    domain: &str,
    expiry: DateTime<Utc>,
) -> anyhow::Result<()> {
    let notifications = crate::beat::notification_list(&state.db, monitor.id).await?;
    if notifications.is_empty() {
        return Ok(());
    }
    let days_remaining = (expiry - Utc::now()).num_days();
    // Thresholds below the remaining days were sent before a renewal: allow them again.
    sqlx::query(
        "DELETE FROM notification_sent_history WHERE type = $1 AND monitor_id = $2 AND days < $3",
    )
    .bind(KIND)
    .bind(monitor.id)
    .bind(days_remaining)
    .execute(&state.db)
    .await?;
    let mut thresholds = crate::tls::notify_days(&state.db, "domainExpiryNotifyDays").await?;
    thresholds.sort_unstable();
    for target in thresholds {
        if days_remaining > target
            || crate::tls::sent_within(&state.db, KIND, monitor.id, target).await?
        {
            continue;
        }
        let msg = format!("Domain name {domain} will expire in {days_remaining} days");
        let details = serde_json::json!({
            "kind": "domain",
            "domain": domain,
            "days": days_remaining,
            "expiresOn": expiry,
            "monitorId": monitor.id,
            "monitorName": monitor.name,
            "monitorTarget": monitor.url.as_deref().map(ruptime_plugin::notify_util::redact_url).or_else(|| monitor.hostname.clone()),
        });
        if crate::tls::send_all(state, &notifications, &msg, details).await {
            crate::tls::mark_sent(&state.db, KIND, monitor.id, target).await?;
            return Ok(());
        }
    }
    Ok(())
}

/// Domain expiry step of a beat (upstream monitor.js): check support, refresh the cached expiry
/// and notify. Does nothing unless the monitor's option is on; unsupported targets only log.
pub async fn handle(state: &AppState, monitor: &Monitor, bootstrap: &str) -> anyhow::Result<()> {
    if !enabled(monitor) {
        return Ok(());
    }
    let support = match check_support(&state.http, bootstrap, monitor).await {
        Ok(support) => support,
        Err(e) => {
            if e.key == NO_RDAP {
                let suffix = e
                    .meta
                    .get("publicSuffix")
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                tracing::warn!(
                    "Domain expiry unsupported for '.{suffix}' because it lacks an RDAP endpoint in the IANA database. This isn't a ruptime bug, a limitation of your registry. If an RDAP server exists, ask your registrar politely to submit it to IANA so expiry checks can work."
                );
            }
            return Ok(());
        }
    };
    match check_expiry(state, &support).await? {
        Some(expiry) => send_notifications(state, monitor, &support.domain, expiry).await,
        None => {
            tracing::debug!(
                "Failed getting expiration date for domain {}",
                support.domain
            );
            Ok(())
        }
    }
}

/// Start of the last `handle` run per monitor. Kept across restarts, so an edit during a run cannot start a
/// second one that sends the same threshold twice; one small entry per monitor that ever ran.
static LAST_RUN: std::sync::Mutex<BTreeMap<i64, Instant>> = std::sync::Mutex::new(BTreeMap::new());
/// The answer changes daily: run at most hourly per monitor instead of on every beat.
const RUN_EVERY: Duration = Duration::from_secs(3600);

/// Record a run of `id` at `now` unless one started within [`RUN_EVERY`].
fn claim(last: &mut BTreeMap<i64, Instant>, id: i64, now: Instant) -> bool {
    if last
        .get(&id)
        .is_some_and(|t| now.saturating_duration_since(*t) < RUN_EVERY)
    {
        return false;
    }
    last.insert(id, now);
    true
}

/// Run `handle` for the monitor in the background, at most once an hour per monitor (so also one
/// run at a time: every lookup is bounded by `HTTP_TIMEOUT`), so RDAP never sits between a check
/// and its DOWN/UP notification.
pub(crate) fn spawn(state: &AppState, monitor: &Monitor) {
    if !enabled(monitor)
        || !LAST_RUN
            .lock()
            .is_ok_and(|mut l| claim(&mut l, monitor.id, Instant::now()))
    {
        return;
    }
    let (state, monitor) = (state.clone(), monitor.clone());
    tokio::spawn(async move {
        if let Err(e) = handle(&state, &monitor, IANA_RDAP_DNS).await {
            tracing::warn!("monitor {}: domain expiry: {e:#}", monitor.id);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::Router;
    use axum::routing::get;

    fn mon(kind: &str, url: Option<&str>, hostname: Option<&str>) -> Monitor {
        Monitor {
            kind: kind.into(),
            url: url.map(str::to_string),
            hostname: hostname.map(str::to_string),
            ..Default::default()
        }
    }

    fn http(url: &str) -> Result<(String, String), Unsupported> {
        parse_target(&mon("http", Some(url), None))
    }

    fn ok(domain: &str, suffix: &str) -> Result<(String, String), Unsupported> {
        Ok((domain.into(), suffix.into()))
    }

    // Ported from upstream test-domain.js checkSupport() cases.
    #[test]
    fn parses_upstream_cases() {
        assert_eq!(http("https://www.google.com"), ok("google.com", "com"));
        assert_eq!(
            http("https://api.staging.example.com/v1/users"),
            ok("example.com", "com")
        );
        assert_eq!(http("https://record.com.br"), ok("record.com.br", "com.br"));
        assert_eq!(
            http("https://mail.subdomain.example.org"),
            ok("example.org", "org")
        );
        assert_eq!(
            http("https://example.com:8080/api"),
            ok("example.com", "com")
        );
        assert_eq!(
            http("https://example.com/search?q=test&page=1"),
            ok("example.com", "com")
        );
        for m in [mon("http", Some(""), None), mon("http", None, None)] {
            assert_eq!(parse_target(&m).map_err(|e| e.key), Err(MISSING_TARGET));
        }
        let e = http("https://example.local").err();
        assert_eq!(
            e,
            Some(unsupported(
                NOT_ICANN,
                json!({"domain": "example.local", "publicSuffix": "local"})
            ))
        );
    }

    #[test]
    fn parses_edge_cases() {
        // Private PSL section ignored (tldts default): github.io is the registrable domain.
        assert_eq!(http("https://foo.github.io"), ok("github.io", "io"));
        assert_eq!(
            http("https://x.blogspot.co.uk/"),
            ok("blogspot.co.uk", "co.uk")
        );
        assert_eq!(http("https://Example.COM./"), ok("example.com", "com"));
        for target in [
            "https://127.0.0.1/",
            "https://[::1]:8080/",
            "https://localhost",
        ] {
            assert_eq!(http(target).map_err(|e| e.key), Err(NOT_ICANN), "{target}");
        }
        // Bare suffix: no registrable domain.
        assert_eq!(
            http("https://co.uk").map_err(|e| e.key),
            Err(MISSING_TARGET)
        );
        assert_eq!(
            parse_target(&mon("port", None, Some("db.example.net"))),
            ok("example.net", "net")
        );
        // Bare IDN hostname: punycode like a URL host, so it matches the xn-- bootstrap entry.
        assert_eq!(
            parse_target(&mon("port", None, Some("db.example.みんな"))),
            ok("example.xn--q9jyb4c", "xn--q9jyb4c")
        );
        assert_eq!(
            parse_target(&mon("dns", None, Some("10.0.0.1"))).map_err(|e| e.key),
            Err(NOT_ICANN)
        );
        let mut grpc = mon("grpc-keyword", None, None);
        grpc.config
            .insert("grpcUrl".into(), json!("grpc.example.io:443"));
        assert_eq!(parse_target(&grpc), ok("example.io", "io"));
        assert_eq!(
            parse_target(&mon("push", None, None)).map_err(|e| e.key),
            Err(UNSUPPORTED_TYPE)
        );
    }

    #[test]
    fn runs_at_most_hourly_per_monitor() {
        let mut last = BTreeMap::new();
        let t = Instant::now();
        assert!(claim(&mut last, 1, t));
        assert!(!claim(&mut last, 1, t + Duration::from_secs(3599)));
        assert!(claim(&mut last, 2, t), "per monitor");
        assert!(claim(&mut last, 1, t + RUN_EVERY));
    }

    #[test]
    fn enabled_reads_config_flag() {
        let mut m = mon("http", Some("https://example.com"), None);
        assert!(!enabled(&m));
        m.config
            .insert("domainExpiryNotification".into(), json!(true));
        assert!(enabled(&m));
    }

    #[test]
    fn finds_rdap_server_and_expiry() {
        let data = json!({"services": [[["net", "com"], ["https://rdap.example/com/v1/", "http://other/"]], [["br"], ["https://rdap.br/"]]]});
        assert_eq!(
            find_server(&data, "com").as_deref(),
            Some("https://rdap.example/com/v1/")
        );
        assert_eq!(
            find_server(&data, "com.br").as_deref(),
            Some("https://rdap.br/")
        );
        assert_eq!(find_server(&data, "org"), None);
        let offline: Value = serde_json::from_str(OFFLINE_RDAP_DNS).unwrap_or_default();
        assert_eq!(
            find_server(&offline, "com").as_deref(),
            Some("https://rdap.verisign.com/com/v1/")
        );

        let rdap = json!({"events": [
            {"eventAction": "registration", "eventDate": "1997-09-15T04:00:00Z"},
            {"eventAction": "expiration", "eventDate": "2028-09-14T04:00:00Z"}
        ]});
        assert_eq!(
            parse_expiry(&rdap).map(|d| d.to_rfc3339()),
            Some("2028-09-14T04:00:00+00:00".into())
        );
        assert_eq!(parse_expiry(&json!({"events": []})), None);
        assert_eq!(parse_expiry(&json!({})), None);
        assert_eq!(
            parse_expiry(&json!({"events": [{"eventAction": "expiration", "eventDate": "soon"}]})),
            None
        );
    }

    #[tokio::test]
    async fn bootstrap_and_rdap_lookup_against_mock_server() -> anyhow::Result<()> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let services = json!({"services": [[["com"], [format!("{base}/rdap/")]]]});
        let app = Router::new()
            .route("/dns.json", get(move || async move { axum::Json(services) }))
            .route(
                "/rdap/domain/example.com",
                get(|| async {
                    axum::Json(json!({"events": [{"eventAction": "expiration", "eventDate": "2030-01-02T03:04:05Z"}]}))
                }),
            );
        tokio::spawn(async move { axum::serve(listener, app).await });
        let client = reqwest::Client::new();
        let bootstrap = format!("{base}/dns.json");

        let s = check_support(
            &client,
            &bootstrap,
            &mon("http", Some("https://www.example.com/x"), None),
        )
        .await
        .map_err(|e| anyhow::anyhow!("{e}"))?;
        assert_eq!((s.domain.as_str(), s.tld.as_str()), ("example.com", "com"));
        assert_eq!(s.rdap, format!("{base}/rdap/"));
        let expiry = lookup_expiry(&client, &s.rdap, &s.domain).await?;
        assert_eq!(
            expiry.map(|d| d.to_rfc3339()),
            Some("2030-01-02T03:04:05+00:00".into())
        );
        assert!(
            lookup_expiry(&client, &s.rdap, "missing.com")
                .await
                .is_err(),
            "404 is an error"
        );

        let e = check_support(
            &client,
            &bootstrap,
            &mon("http", Some("https://example.org"), None),
        )
        .await;
        assert_eq!(e, Err(unsupported(NO_RDAP, json!({"publicSuffix": "org"}))));
        Ok(())
    }
}
