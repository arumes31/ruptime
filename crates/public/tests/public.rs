//! Integration tests against Postgres. DATABASE_URL defaults to the `agent_public` test database.
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use axum::body::Body;
use axum::http::{Request, StatusCode};
use ruptime_plugin::{MonitorRegistry, NotifierRegistry};
use ruptime_state::{AppState, Config, sqlx};
use serde_json::Value;
use tower::ServiceExt;

const DEFAULT_DB: &str = "postgres://postgres:ruptime@localhost:55432/agent_public";

async fn state() -> AppState {
    let url = std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_DB.into());
    let db = ruptime_state::connect(&url)
        .await
        .unwrap_or_else(|e| panic!("connect + migrate: {e:?}"));
    let (events, _) = tokio::sync::broadcast::channel(16);
    let (engine, _) = tokio::sync::mpsc::unbounded_channel();
    AppState {
        db,
        config: Arc::new(Config {
            database_url: url,
            host: "127.0.0.1".into(),
            port: 0,
            web_dir: "tests/fixtures/web".into(),
            data_dir: ".".into(),
            cookie_secure: false,
        }),
        monitors: Arc::new(MonitorRegistry::default()),
        notifiers: Arc::new(NotifierRegistry::default()),
        events,
        engine,
        http: reqwest::Client::new(),
    }
}

/// Unique suffix so parallel tests sharing one database never collide.
fn unique(prefix: &str) -> String {
    // Process id + start time tell runs apart (rows stay in the database); the counter tells calls apart.
    static RUN: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| {
        let start = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_micros());
        format!("{}-{start}", std::process::id())
    });
    static N: AtomicU32 = AtomicU32::new(0);
    format!("{prefix}-{}-{}", *RUN, N.fetch_add(1, Ordering::Relaxed))
}

struct Res {
    status: StatusCode,
    headers: axum::http::HeaderMap,
    body: String,
}

impl Res {
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).expect("json body")
    }
}

async fn send(state: &AppState, method: &str, uri: &str, auth: Option<&str>) -> Res {
    let auth: Vec<_> = auth.map(|a| ("authorization", a)).into_iter().collect();
    request(state, method, uri, &auth).await
}

/// Request with extra headers; `host` defaults to localhost:3001.
async fn request(state: &AppState, method: &str, uri: &str, headers: &[(&str, &str)]) -> Res {
    let app = ruptime_public::router().with_state(state.clone());
    let mut req = Request::builder().method(method).uri(uri);
    if !headers.iter().any(|(k, _)| *k == "host") {
        req = req.header("host", "localhost:3001");
    }
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let res = app
        .oneshot(req.body(Body::empty()).expect("request"))
        .await
        .expect("response");
    let status = res.status();
    let headers = res.headers().clone();
    let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .expect("body");
    Res {
        status,
        headers,
        body: String::from_utf8_lossy(&bytes).into_owned(),
    }
}

async fn get(state: &AppState, uri: &str) -> Res {
    send(state, "GET", uri, None).await
}

async fn monitor(db: &sqlx::PgPool, kind: &str, active: bool, token: Option<&str>) -> i64 {
    sqlx::query_scalar("INSERT INTO monitors (name, type, active, push_token, url) VALUES ($1, $2, $3, $4, 'https://example.com') RETURNING id")
        .bind(unique("mon"))
        .bind(kind)
        .bind(active)
        .bind(token)
        .fetch_one(db)
        .await
        .unwrap_or_else(|e| panic!("insert monitor: {e:?}"))
}

async fn beat(db: &sqlx::PgPool, monitor_id: i64, status: i16, ping: Option<f64>) {
    sqlx::query("INSERT INTO heartbeats (monitor_id, status, msg, time, ping) VALUES ($1, $2, 'x', now(), $3)")
        .bind(monitor_id)
        .bind(status)
        .bind(ping)
        .execute(db)
        .await
        .unwrap_or_else(|e| panic!("insert beat: {e:?}"));
}

/// Page with one public group (monitor with send_url + custom_url) and one private group.
async fn page(db: &sqlx::PgPool, published: bool, monitor_id: i64, private_monitor: i64) -> String {
    let slug = unique("page");
    let page_id: i64 = sqlx::query_scalar("INSERT INTO status_pages (slug, title, published) VALUES ($1, 'Test Page', $2) RETURNING id")
        .bind(&slug)
        .bind(published)
        .fetch_one(db)
        .await
        .unwrap_or_else(|e| panic!("page: {e:?}"));
    for (public, mid) in [(true, monitor_id), (false, private_monitor)] {
        let group: i64 = sqlx::query_scalar(
            "INSERT INTO status_page_groups (status_page_id, name, public) VALUES ($1, 'G', $2) RETURNING id",
        )
        .bind(page_id)
        .bind(public)
        .fetch_one(db)
        .await
        .unwrap_or_else(|e| panic!("group: {e:?}"));
        sqlx::query("INSERT INTO status_page_group_monitors (group_id, monitor_id, send_url, custom_url) VALUES ($1, $2, TRUE, 'https://custom')")
            .bind(group)
            .bind(mid)
            .execute(db)
            .await
            .unwrap_or_else(|e| panic!("group monitor: {e:?}"));
    }
    sqlx::query(
        "INSERT INTO incidents (status_page_id, title, content) VALUES ($1, 'Outage', 'details')",
    )
    .bind(page_id)
    .execute(db)
    .await
    .unwrap_or_else(|e| panic!("incident: {e:?}"));
    slug
}

async fn set(db: &sqlx::PgPool, key: &str, value: Value) {
    ruptime_state::set_setting(db, key, &value)
        .await
        .unwrap_or_else(|e| panic!("setting: {e:?}"));
}

async fn exec(db: &sqlx::PgPool, sql: &'static str, arg: &str) {
    sqlx::query(sql)
        .bind(arg)
        .execute(db)
        .await
        .unwrap_or_else(|e| panic!("{sql}: {e:?}"));
}

async fn latest(db: &sqlx::PgPool, monitor_id: i64) -> (i16, String, Option<f64>, bool) {
    sqlx::query_as("SELECT status, msg, ping, important FROM heartbeats WHERE monitor_id = $1 ORDER BY id DESC LIMIT 1")
        .bind(monitor_id)
        .fetch_one(db)
        .await
        .unwrap_or_else(|e| panic!("latest beat: {e:?}"))
}

#[tokio::test]
async fn push_with_valid_token_stores_beats() {
    let s = state().await;
    let token = unique("tok");
    let id = monitor(&s.db, "push", true, Some(&token)).await;

    // A repeated msg keeps the first value (upstream test-push-api.ts).
    let r = get(
        &s,
        &format!("/api/push/{token}?status=up&msg=FIRST&msg=SECOND&ping=1.8"),
    )
    .await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.json(), serde_json::json!({ "ok": true }));
    assert_eq!(
        latest(&s.db, id).await,
        (1, "FIRST".into(), Some(1.8), true)
    );

    let r = send(&s, "POST", &format!("/api/push/{token}?status=down"), None).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(latest(&s.db, id).await, (0, "OK".into(), None, true));

    let r = get(&s, &format!("/api/push/{token}?status=down&ping=0")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(latest(&s.db, id).await, (0, "OK".into(), None, false));
}

/// upstream: only `status=down` skips the retries; any other non-up value is a normal down result.
#[tokio::test]
async fn push_unknown_status_goes_through_retries() {
    let s = state().await;
    let token = unique("tok");
    let id = monitor(&s.db, "push", true, Some(&token)).await;
    sqlx::query("UPDATE monitors SET max_retries = 3 WHERE id = $1")
        .bind(id)
        .execute(&s.db)
        .await
        .unwrap_or_else(|e| panic!("retries: {e:?}"));

    // Express also matches the trailing slash.
    let r = get(&s, &format!("/api/push/{token}/?status=up")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(latest(&s.db, id).await.0, 1);

    let r = get(&s, &format!("/api/push/{token}?status=foo")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(latest(&s.db, id).await.0, 2, "pending while retrying");

    let r = get(&s, &format!("/api/push/{token}?status=down")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(latest(&s.db, id).await.0, 0, "explicit down");
}

#[tokio::test]
async fn push_rejects_unknown_paused_and_bad_ping() {
    let s = state().await;
    let r = get(&s, &format!("/api/push/{}", unique("nope"))).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(
        r.json(),
        serde_json::json!({ "ok": false, "msg": "Monitor not found or not active." })
    );

    let paused = unique("tok");
    monitor(&s.db, "push", false, Some(&paused)).await;
    let r = get(&s, &format!("/api/push/{paused}")).await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(r.json()["ok"], false);

    let http = unique("tok");
    monitor(&s.db, "http", true, Some(&http)).await;
    assert_eq!(
        get(&s, &format!("/api/push/{http}")).await.status,
        StatusCode::NOT_FOUND
    );

    let r = get(&s, &format!("/api/push/{paused}?ping=-5")).await;
    assert_eq!(
        r.json()["msg"],
        "Invalid ping value. Must be between 0 and 100000000000 ms."
    );
}

#[tokio::test]
async fn published_status_page_json_and_heartbeats() {
    let s = state().await;
    let public = monitor(&s.db, "http", true, None).await;
    let private = monitor(&s.db, "http", true, None).await;
    beat(&s.db, public, 1, Some(12.0)).await;
    let slug = page(&s.db, true, public, private).await;

    exec(
        &s.db,
        "UPDATE status_pages SET analytics_type = 'umami', analytics_id = 'site-1', show_certificate_expiry = TRUE,
         analytics_script_url = 'https://u.example/s.js', show_only_last_heartbeat = TRUE WHERE slug = $1",
        &slug,
    )
    .await;
    // A private response body must never reach the public routes.
    sqlx::query("UPDATE heartbeats SET response = 'SECRET-BODY' WHERE monitor_id = $1")
        .bind(public)
        .execute(&s.db)
        .await
        .unwrap_or_else(|e| panic!("response: {e:?}"));
    let maintenance: i64 = sqlx::query_scalar(
        "INSERT INTO maintenance (title, strategy) VALUES ('Upgrade', 'manual') RETURNING id",
    )
    .fetch_one(&s.db)
    .await
    .unwrap_or_else(|e| panic!("maintenance: {e:?}"));
    sqlx::query(
        "INSERT INTO maintenance_status_pages (maintenance_id, status_page_id)
         SELECT $1, id FROM status_pages WHERE slug = $2",
    )
    .bind(maintenance)
    .bind(&slug)
    .execute(&s.db)
    .await
    .unwrap_or_else(|e| panic!("maintenance page: {e:?}"));

    let r = get(&s, &format!("/api/status-page/{}/", slug.to_uppercase())).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers["cache-control"], "no-store");
    let j = r.json();
    let config = &j["config"];
    assert_eq!(config["slug"], slug.as_str());
    assert_eq!(config["id"], 0, "the numeric id is not public");
    assert_eq!(config["icon"], "/icon.svg");
    assert_eq!(config["analytics_type"], "umami");
    assert_eq!(config["analytics_id"], "site-1");
    assert_eq!(config["analytics_script_url"], "https://u.example/s.js");
    assert_eq!(config["show_only_last_heartbeat"], true);
    assert_eq!(config["rss_title"], Value::Null);
    let groups = config["groups"].as_array().expect("groups");
    assert_eq!(groups.len(), 1, "private groups are hidden");
    let m = &groups[0]["monitors"][0];
    assert_eq!(m["monitor_id"], public);
    assert_eq!(m["url"], "https://custom");
    assert!(m.get("custom_url").is_none());
    assert_eq!(m["type"], "http");
    assert_eq!(
        m["cert_valid"], false,
        "no TLS info yet (upstream validCert)"
    );
    assert_eq!(m["cert_expiry_days"], Value::Null);
    assert_eq!(j["incidents"][0]["title"], "Outage");
    let mt = &j["maintenance"][0];
    assert_eq!(mt["title"], "Upgrade");
    assert_eq!(mt["status"], "under-maintenance");
    assert!(mt["timeslots"].is_array());
    assert!(mt["timezone_offset"].is_string());
    assert_eq!(mt["status_page_ids"], serde_json::json!([]));
    assert_eq!(mt["monitor_ids"], serde_json::json!([]));
    assert!(!r.body.contains("SECRET-BODY"));

    let r = get(&s, &format!("/api/status-page/heartbeat/{slug}")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers["cache-control"], "no-store");
    assert!(!r.body.contains("SECRET-BODY"));
    let j = r.json();
    assert_eq!(j["heartbeatList"][public.to_string()][0]["status"], 1);
    assert_eq!(
        j["heartbeatList"][public.to_string()][0]["msg"],
        "",
        "msg is hidden from the public, as upstream"
    );
    assert!(j["heartbeatList"].get(private.to_string()).is_none());
    assert!(j["uptimeList"].get(format!("{public}_24")).is_some());

    let r = get(&s, &format!("/api/status-page/{slug}/manifest.json")).await;
    assert_eq!(r.json()["start_url"], format!("/status/{slug}"));

    let r = get(&s, &format!("/api/status-page/{slug}/badge")).await;
    assert!(r.body.contains(">Up</text>"), "{}", r.body);

    let r = get(&s, &format!("/status/{slug}/rss")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("<title>Test Page RSS Feed</title>"));
    assert!(
        r.body
            .contains(&format!("<link>http://localhost:3001/status/{slug}</link>"))
    );
    assert!(r.body.contains("All Systems Operational"));

    // `rss_title` replaces the title; behind a trusted proxy the link takes the forwarded scheme and host.
    exec(
        &s.db,
        "UPDATE status_pages SET rss_title = 'Custom Feed' WHERE slug = $1",
        &slug,
    )
    .await;
    let forwarded = [
        ("x-forwarded-proto", "https, http"),
        ("x-forwarded-host", "status.example"),
    ];
    let r = request(&s, "GET", &format!("/status/{slug}/rss"), &forwarded).await;
    assert!(r.body.contains("<title>Custom Feed</title>"), "{}", r.body);
    assert!(r.body.contains("<link>http://localhost:3001/status/"));
    set(&s.db, "trustProxy", Value::Bool(true)).await;
    let r = request(&s, "GET", &format!("/status/{slug}/rss"), &forwarded).await;
    set(&s.db, "trustProxy", Value::Bool(false)).await;
    assert!(
        r.body.contains(&format!(
            "<link>https://status.example/status/{slug}</link>"
        )),
        "{}",
        r.body
    );
}

/// Revision 3: server-rendered head for status pages, the entry page and the SPA fallback.
#[tokio::test]
async fn status_page_html_and_entry_page() {
    let s = state().await;
    let m = monitor(&s.db, "http", true, None).await;
    let slug = page(&s.db, true, m, m).await;
    exec(
        &s.db,
        "UPDATE status_pages SET title = 'Shop <Status>', description = 'All **good** <b>here</b>', icon = '/upload/logo.png',
         analytics_type = 'google', analytics_id = 'G-TEST' WHERE slug = $1",
        &slug,
    )
    .await;

    let r = get(&s, &format!("/status/{}", slug.to_uppercase())).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers["content-type"], "text/html; charset=utf-8");
    assert_eq!(r.headers["cache-control"], "no-store");
    for part in [
        "<title>Shop &lt;Status&gt;</title>".to_string(),
        "<meta name=\"description\" content=\"All good here\">".to_string(),
        "<meta property=\"og:title\" content=\"Shop &lt;Status&gt;\">".to_string(),
        "<meta property=\"og:type\" content=\"website\">".to_string(),
        "<link rel=\"icon\" href=\"/upload/logo.png\">".to_string(),
        format!("<link rel=\"manifest\" href=\"/api/status-page/{slug}/manifest.json\">"),
        "<script id=\"ruptime-analytics\" async src=\"https://www.googletagmanager.com/gtag/js?id=G-TEST\">".to_string(),
        // The SPA still boots.
        "<link rel=\"stylesheet\" href=\"/style-test.css\">".to_string(),
        "import init from '/ruptime-web-test.js';".to_string(),
        // upstream renderHTML: the page JSON preloaded, escaped for the script context.
        "<script id=\"preload-data\" data-json=\"{}\">window.preloadData = {".to_string(),
        r#""title":"Shop \u003cStatus\u003e""#.to_string(),
        "\"title\":\"Outage\"".to_string(),
    ] {
        assert!(r.body.contains(&part), "missing {part} in {}", r.body);
    }
    assert!(!r.body.contains("favicon.ico"));
    // The analytics script runs under a policy, and without a link to windows of the admin UI.
    assert!(
        r.body
            .contains("meta.httpEquiv = 'Content-Security-Policy'")
    );
    assert_eq!(r.headers["cross-origin-opener-policy"], "same-origin");
    // No analytics where the policy would not hold, such as a window opened by the script itself.
    for header in [
        ("host", "[::1]:3001"),
        ("host", "my_host:3001"),
        ("sec-fetch-site", "same-origin"),
    ] {
        let r = request(&s, "GET", &format!("/status/{slug}"), &[header]).await;
        assert_eq!(r.status, StatusCode::OK);
        assert!(!r.body.contains("ruptime-analytics") && !r.body.contains("meta.httpEquiv"));
        assert!(!r.headers.contains_key("cross-origin-opener-policy"));
    }

    let index = std::fs::read_to_string("tests/fixtures/web/index.html").expect("fixture");
    for uri in [
        format!("/status/{}", unique("missing")),
        format!("/status/{}", page(&s.db, false, m, m).await),
    ] {
        let r = get(&s, &uri).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{uri}");
        assert_eq!(r.body, index);
    }
    // Slug "default" may or may not exist in the shared database; both answers are HTML.
    for uri in ["/status", "/status/", "/status-page"] {
        let r = get(&s, uri).await;
        assert!(
            matches!(r.status, StatusCode::OK | StatusCode::NOT_FOUND),
            "{uri}"
        );
        assert!(r.body.starts_with("<!doctype html>"), "{uri}");
    }

    use axum::response::IntoResponse;
    let res = ruptime_public::spa_index(axum::extract::State(s.clone()))
        .await
        .into_response();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["cache-control"], "no-cache");
    assert_eq!(res.headers()["content-type"], "text/html; charset=utf-8");
    let body = axum::body::to_bytes(res.into_body(), 1 << 20)
        .await
        .expect("body");
    assert_eq!(body, index.as_bytes());

    // GET /: a mapped domain serves its page without a redirect.
    let domain = format!("{}.example", unique("host"));
    sqlx::query("INSERT INTO status_page_domains (status_page_id, domain) SELECT id, $1 FROM status_pages WHERE slug = $2")
        .bind(&domain)
        .bind(&slug)
        .execute(&s.db)
        .await
        .unwrap_or_else(|e| panic!("domain: {e:?}"));
    let r = request(&s, "GET", "/", &[("host", &format!("{domain}:8443"))]).await;
    assert_eq!(r.status, StatusCode::OK);
    assert!(r.body.contains("<title>Shop &lt;Status&gt;</title>"));

    // Otherwise the entry page setting decides (global, so both cases live here).
    set(&s.db, "entryPage", Value::from("statusPage-shop")).await;
    let r = get(&s, "/").await;
    set(&s.db, "entryPage", Value::from("dashboard")).await;
    assert_eq!(r.status, StatusCode::FOUND);
    assert_eq!(r.headers["location"], "/status/shop");
    let r = get(&s, "/").await;
    assert_eq!(r.status, StatusCode::FOUND);
    assert_eq!(r.headers["location"], "/dashboard");

    let r = get(&s, "/.well-known/change-password").await;
    assert_eq!(r.status, StatusCode::FOUND);
    assert_eq!(r.headers["location"], "/settings/security");
}

#[tokio::test]
async fn a_published_monitor_url_has_no_login() {
    let s = state().await;
    let m = monitor(&s.db, "http", true, None).await;
    let slug = page(&s.db, true, m, m).await;
    for sql in [
        "UPDATE monitors SET url = 'https://user:pw@h.example/x?y=1' WHERE id = $1",
        "UPDATE status_page_group_monitors SET custom_url = NULL WHERE monitor_id = $1",
    ] {
        sqlx::query(sql)
            .bind(m)
            .execute(&s.db)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e:?}"));
    }
    let r = get(&s, &format!("/api/status-page/{slug}")).await;
    assert_eq!(
        r.json()["config"]["groups"][0]["monitors"][0]["url"],
        "https://h.example/x?y=1"
    );
}

#[tokio::test]
async fn unpublished_or_missing_status_page_is_404() {
    let s = state().await;
    let m = monitor(&s.db, "http", true, None).await;
    let slug = page(&s.db, false, m, m).await;
    for uri in [
        format!("/api/status-page/{slug}"),
        format!("/api/status-page/{}", unique("missing")),
        format!("/api/status-page/{slug}/incident-history"),
        format!("/api/status-page/{}/incident-history", unique("missing")),
    ] {
        let r = get(&s, &uri).await;
        assert_eq!(r.status, StatusCode::NOT_FOUND, "{uri}");
        assert_eq!(
            r.json(),
            serde_json::json!({ "status": "fail", "msg": "Status Page Not Found" })
        );
    }
    assert_eq!(
        get(&s, &format!("/status/{slug}/rss")).await.status,
        StatusCode::NOT_FOUND
    );
    // upstream answers empty lists for a slug it does not know.
    for slug in [slug, unique("missing")] {
        let r = get(&s, &format!("/api/status-page/heartbeat/{slug}")).await;
        assert_eq!(r.status, StatusCode::OK);
        assert_eq!(
            r.json(),
            serde_json::json!({ "heartbeatList": {}, "uptimeList": {} })
        );
    }
}

/// upstream `getIncidentHistory`: all incidents, newest first, 10 per page, cursor = last `created_date`.
#[tokio::test]
async fn incident_history_pages() {
    let s = state().await;
    let m = monitor(&s.db, "http", true, None).await;
    let slug = page(&s.db, true, m, m).await;
    // 11 older incidents next to the page's pinned "Outage"; resolved ones are history too. "old 9" and
    // "old 10" share a timestamp across the page boundary (id breaks the tie, newest id first).
    sqlx::query(
        "INSERT INTO incidents (status_page_id, title, resolved, pin, created_date)
         SELECT p.id, 'old ' || n, n % 2 = 0, FALSE,
                date_trunc('second', now()) - (CASE WHEN n = 10 THEN 9 ELSE n END) * interval '1 minute'
         FROM status_pages p, generate_series(1, 11) n WHERE p.slug = $1",
    )
    .bind(&slug)
    .execute(&s.db)
    .await
    .unwrap_or_else(|e| panic!("incidents: {e:?}"));

    let r = get(&s, &format!("/api/status-page/{slug}/incident-history")).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    assert_eq!(r.headers["cache-control"], "no-store");
    let j = r.json();
    let titles = |j: &Value| -> Vec<String> {
        j["incidents"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|i| i["title"].as_str().unwrap_or("").to_string())
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut expected = vec!["Outage".to_string()];
    expected.extend((1..=8).map(|n| format!("old {n}")));
    expected.push("old 10".into());
    assert_eq!(titles(&j), expected);
    assert_eq!(
        (j["ok"].clone(), j["total"].clone(), j["hasMore"].clone()),
        (true.into(), 12.into(), true.into())
    );
    let last = &j["incidents"][9];
    let (date, id) = j["nextCursor"]
        .as_str()
        .and_then(|c| c.rsplit_once('|'))
        .unwrap_or_default();
    assert_eq!(id, last["id"].to_string());
    assert_eq!(
        date.parse::<chrono::DateTime<chrono::Utc>>().ok(),
        last["created_date"].as_str().and_then(|d| d.parse().ok())
    );
    assert_eq!(j["incidents"][2]["resolved"], true);

    let cursor = j["nextCursor"].as_str().unwrap_or_default().to_string();
    let r = get(
        &s,
        &format!(
            "/api/status-page/{slug}/incident-history?cursor={}",
            cursor.replace('|', "%7C")
        ),
    )
    .await;
    let j = r.json();
    assert_eq!(titles(&j), ["old 9", "old 11"]);
    assert_eq!(
        (
            j["total"].clone(),
            j["hasMore"].clone(),
            j["nextCursor"].clone()
        ),
        (12.into(), false.into(), Value::Null)
    );

    // upstream's plain database date works as a cursor too (strictly older, like upstream); garbage does not.
    let created: chrono::DateTime<chrono::Utc> = date.parse().unwrap_or_default();
    let db_format = created.format("%Y-%m-%d%%20%H:%M:%S%.6f");
    let r = get(
        &s,
        &format!("/api/status-page/{slug}/incident-history?cursor={db_format}"),
    )
    .await;
    assert_eq!(titles(&r.json()), ["old 11"]);
    let r = get(
        &s,
        &format!("/api/status-page/{slug}/incident-history?cursor=nope"),
    )
    .await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(
        r.json(),
        serde_json::json!({ "status": "fail", "msg": "Invalid cursor" })
    );
}

#[tokio::test]
async fn monitor_badges() {
    let s = state().await;
    let public = monitor(&s.db, "http", true, None).await;
    let hidden = monitor(&s.db, "http", true, None).await;
    beat(&s.db, public, 1, Some(42.7)).await;
    page(&s.db, true, public, hidden).await;

    let r = get(&s, &format!("/api/badge/{public}/status")).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(r.headers["content-type"], "image/svg+xml; charset=utf-8");
    assert_eq!(r.headers["access-control-allow-origin"], "*");
    assert!(
        r.body
            .starts_with("<svg xmlns=\"http://www.w3.org/2000/svg\"")
    );
    assert!(r.body.contains("aria-label=\"Status: Up\""));
    assert!(r.body.contains("fill=\"#66c20a\""));

    let r = get(
        &s,
        &format!("/api/badge/{public}/status?upLabel=Online&label=API&style=for-the-badge"),
    )
    .await;
    assert!(r.body.contains("aria-label=\"API: ONLINE\""), "{}", r.body);

    let r = get(&s, &format!("/api/badge/{public}/response")).await;
    assert!(
        r.body.contains("aria-label=\"Response: 42ms\""),
        "{}",
        r.body
    );

    let r = get(&s, &format!("/api/badge/{public}/uptime/7d?value=0.995")).await;
    assert!(
        r.body.contains("aria-label=\"Uptime (7h): 99.50%\""),
        "{}",
        r.body
    );

    let r = get(&s, &format!("/api/badge/{public}/cert-exp")).await;
    assert!(r.body.contains("aria-label=\"No/Bad Cert\""), "{}", r.body);

    let r = get(&s, &format!("/api/badge/{hidden}/status")).await;
    assert!(r.body.contains("aria-label=\"N/A\""));

    // A public group on an unpublished page does not make the monitor public.
    let draft = monitor(&s.db, "http", true, None).await;
    beat(&s.db, draft, 1, Some(1.0)).await;
    page(&s.db, false, draft, hidden).await;
    let r = get(&s, &format!("/api/badge/{draft}/status")).await;
    assert!(r.body.contains("aria-label=\"N/A\""), "{}", r.body);

    let r = get(&s, "/api/badge/abc/status").await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);
    assert_eq!(
        r.json(),
        serde_json::json!({ "status": "fail", "msg": "Invalid monitor ID" })
    );

    let r = get(&s, &format!("/api/badge/{public}/status?style=bogus")).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    let r = get(&s, &format!("/api/badge/{public}/uptime/5x")).await;
    assert_eq!(r.status, StatusCode::FORBIDDEN);

    // Windows in upstream's units, with its limits and error bodies.
    for (uri, label) in [
        ("uptime/60m", "Uptime (60h): "),
        ("uptime/720", "Uptime (720h): "),
        ("uptime/1y", "Uptime (1h): "),
        ("ping/30d/", "Avg. Ping (30h): "),
    ] {
        let r = get(&s, &format!("/api/badge/{public}/{uri}")).await;
        assert_eq!(r.status, StatusCode::OK, "{uri}: {}", r.body);
        assert_eq!(r.headers["cache-control"], "no-store");
        assert!(
            r.body.contains(&format!("aria-label=\"{label}")),
            "{uri}: {}",
            r.body
        );
    }
    for (uri, msg) in [
        ("uptime/721h", "The maximum number of hours is 720"),
        ("uptime/1441m", "The maximum number of minutes is 1440"),
        ("ping/366d", "The maximum number of days is 365"),
        ("ping/2y", "The maximum number of days is 365"),
        ("avg-response/abc", "Invalid duration: NaNh"),
    ] {
        let r = get(&s, &format!("/api/badge/{public}/{uri}")).await;
        assert_eq!(r.status, StatusCode::FORBIDDEN, "{uri}");
        // upstream sets allowAllOrigin before validating, so errors carry it too
        assert_eq!(r.headers["access-control-allow-origin"], "*", "{uri}");
        assert_eq!(
            r.json(),
            serde_json::json!({ "status": "fail", "msg": msg }),
            "{uri}"
        );
    }
    let r = get(&s, "/api/push/").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    assert_eq!(
        r.json(),
        serde_json::json!({ "ok": false, "msg": "Monitor not found or not active." })
    );
    let r = get(&s, "/status/no-such-page/rss").await;
    assert_eq!(r.status, StatusCode::NOT_FOUND);
    let r = get(&s, &format!("/api/badge/{public}/status/")).await;
    assert_eq!(r.status, StatusCode::OK);
}

/// Settings are global, so every /metrics assertion lives in this one test.
#[tokio::test]
async fn metrics_gate_auth_and_format() {
    let s = state().await;
    let id = monitor(&s.db, "http", true, None).await;
    let tag: i64 =
        sqlx::query_scalar("INSERT INTO tags (name, color) VALUES ('env', '#fff') RETURNING id")
            .fetch_one(&s.db)
            .await
            .unwrap_or_else(|e| panic!("tag: {e:?}"));
    sqlx::query("INSERT INTO monitor_tags (monitor_id, tag_id, value) VALUES ($1, $2, 'prod')")
        .bind(id)
        .bind(tag)
        .execute(&s.db)
        .await
        .unwrap_or_else(|e| panic!("monitor tag: {e:?}"));
    beat(&s.db, id, 1, None).await;
    let set = |k: &'static str, v: bool| {
        let db = s.db.clone();
        async move {
            ruptime_state::set_setting(&db, k, &Value::Bool(v))
                .await
                .unwrap_or_else(|e| panic!("setting: {e:?}"))
        }
    };

    set("prometheusApiEnabled", false).await;
    assert_eq!(get(&s, "/metrics").await.status, StatusCode::NOT_FOUND);

    set("prometheusApiEnabled", true).await;
    set("disableAuth", false).await;
    let r = get(&s, "/metrics").await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);
    assert_eq!(r.headers["www-authenticate"], "Basic");
    // "x:uk1_bogus" in base64: not a valid API key.
    let r = send(&s, "GET", "/metrics", Some("Basic eDp1azFfYm9ndXM=")).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);

    // API keys off (upstream `apiAuth`): the dashboard user name and password.
    use base64::Engine;
    let basic = |user: &str, password: &str| {
        let creds = base64::engine::general_purpose::STANDARD.encode(format!("{user}:{password}"));
        format!("Basic {creds}")
    };
    let user = unique("admin");
    exec(
        &s.db,
        "INSERT INTO users (username, password_hash) VALUES ($1, 'x')",
        &user,
    )
    .await;
    ruptime_auth::reset_password(&s.db, Some(&user), "Corr3ct-horse-battery")
        .await
        .unwrap_or_else(|e| panic!("password: {e:?}"));
    set("apiKeysEnabled", false).await;
    let ok = basic(&user, "Corr3ct-horse-battery");
    assert_eq!(
        send(&s, "GET", "/metrics", Some(&ok)).await.status,
        StatusCode::OK
    );
    for bad in [
        basic(&user, "wrong"),
        basic("nobody", "Corr3ct-horse-battery"),
    ] {
        assert_eq!(
            send(&s, "GET", "/metrics", Some(&bad)).await.status,
            StatusCode::UNAUTHORIZED
        );
    }
    // API keys on: the password must be an API key, the user's password no longer works.
    set("apiKeysEnabled", true).await;
    let r = send(&s, "GET", "/metrics", Some(&ok)).await;
    set("apiKeysEnabled", false).await;
    assert_eq!(r.status, StatusCode::UNAUTHORIZED);

    set("disableAuth", true).await;
    let r = get(&s, "/metrics").await;
    set("disableAuth", false).await;
    assert_eq!(r.status, StatusCode::OK);
    assert_eq!(
        r.headers["content-type"],
        "text/plain; version=0.0.4; charset=utf-8"
    );
    assert!(r.body.starts_with("# HELP monitor_cert_days_remaining "));
    assert!(r.body.contains("\n\n# HELP monitor_status Monitor Status (1 = UP, 0= DOWN, 2= PENDING, 3= MAINTENANCE)\n# TYPE monitor_status gauge\n"));
    let labels = format!(
        "env=\"prod\",monitor_id=\"{id}\",monitor_name=\"{}\",monitor_type=\"http\",monitor_url=\"https://example.com\",monitor_hostname=\"null\",monitor_port=\"null\"",
        sqlx::query_scalar::<_, String>("SELECT name FROM monitors WHERE id = $1")
            .bind(id)
            .fetch_one(&s.db)
            .await
            .unwrap_or_else(|e| panic!("name: {e:?}"))
    );
    assert!(
        r.body.contains(&format!("monitor_status{{{labels}}} 1\n")),
        "{}",
        r.body
    );
    assert!(
        r.body
            .contains(&format!("monitor_response_time{{{labels}}} -1\n"))
    );
    assert!(
        r.body
            .contains(&format!("monitor_uptime_ratio{{{labels},window=\"30d\"}} "))
    );
}
