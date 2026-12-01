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
            web_dir: ".".into(),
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
    let app = ruptime_public::router().with_state(state.clone());
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header("host", "localhost:3001");
    if let Some(a) = auth {
        req = req.header("authorization", a);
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

    let r = get(&s, &format!("/api/status-page/{}", slug.to_uppercase())).await;
    assert_eq!(r.status, StatusCode::OK, "{}", r.body);
    let j = r.json();
    assert_eq!(j["config"]["slug"], slug.as_str());
    assert_eq!(j["config"]["icon"], "/icon.svg");
    let groups = j["config"]["groups"].as_array().expect("groups");
    assert_eq!(groups.len(), 1, "private groups are hidden");
    assert_eq!(groups[0]["monitors"][0]["monitor_id"], public);
    assert_eq!(groups[0]["monitors"][0]["url"], "https://custom");
    assert_eq!(j["incidents"][0]["title"], "Outage");
    assert!(j["maintenance"].as_array().is_some());

    let r = get(&s, &format!("/api/status-page/heartbeat/{slug}")).await;
    assert_eq!(r.status, StatusCode::OK);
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
}

#[tokio::test]
async fn unpublished_or_missing_status_page_is_404() {
    let s = state().await;
    let m = monitor(&s.db, "http", true, None).await;
    let slug = page(&s.db, false, m, m).await;
    for uri in [
        format!("/api/status-page/{slug}"),
        format!("/api/status-page/heartbeat/{slug}"),
        format!("/api/status-page/{}", unique("missing")),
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
