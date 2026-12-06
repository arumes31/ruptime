//! Domain expiry against Postgres (database `agent_domexp`) with a local RDAP bootstrap + server.
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::extract::State;
use axum::routing::get;
use chrono::{DateTime, Duration, Utc};
use ruptime_core::{JsonMap, Monitor};
use ruptime_engine::domain_expiry::handle;
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::{MonitorRegistry, Notifier, NotifierRegistry, NotifyContext};
use ruptime_state::{AppState, Config};
use serde_json::json;

#[derive(Default)]
struct Recorder(Mutex<Vec<String>>);

#[async_trait]
impl Notifier for Recorder {
    fn id(&self) -> &'static str {
        "recorder"
    }
    fn name(&self) -> &'static str {
        "Recorder"
    }
    async fn send(&self, _config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        self.0
            .lock()
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .push(ctx.msg.clone());
        Ok("sent".into())
    }
}

#[derive(Default)]
struct Rdap {
    expiry: Mutex<Option<DateTime<Utc>>>,
    hits: AtomicUsize,
    fail: AtomicBool,
}

async fn rdap_domain(
    State(rdap): State<Arc<Rdap>>,
) -> Result<axum::Json<serde_json::Value>, axum::http::StatusCode> {
    rdap.hits.fetch_add(1, Ordering::SeqCst);
    if rdap.fail.load(Ordering::SeqCst) {
        return Err(axum::http::StatusCode::INTERNAL_SERVER_ERROR);
    }
    let date = rdap
        .expiry
        .lock()
        .ok()
        .and_then(|e| *e)
        .map(|d| d.to_rfc3339());
    Ok(axum::Json(
        json!({"events": [{"eventAction": "expiration", "eventDate": date}]}),
    ))
}

fn sent(r: &Recorder) -> Vec<String> {
    r.0.lock().map(|v| v.clone()).unwrap_or_default()
}

#[tokio::test]
async fn caches_expiry_notifies_once_per_threshold_and_resets_on_renewal() -> anyhow::Result<()> {
    let base = std::env::var("TEST_DATABASE_BASE")
        .unwrap_or_else(|_| "postgres://postgres:ruptime@localhost:55432".into());
    let url = format!("{base}/agent_domexp");
    let db = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect(&url)
        .await?;
    sqlx::migrate!("../../migrations").run(&db).await?;
    let recorder = Arc::new(Recorder::default());
    let (events, _) = tokio::sync::broadcast::channel(16);
    let (engine, _) = tokio::sync::mpsc::unbounded_channel();
    let state = AppState {
        db: db.clone(),
        config: Arc::new(Config {
            database_url: url,
            host: "127.0.0.1".into(),
            port: 0,
            web_dir: ".".into(),
            data_dir: ".".into(),
            cookie_secure: false,
        }),
        monitors: Arc::new(MonitorRegistry::from_types([])),
        notifiers: Arc::new(NotifierRegistry::from_providers([
            recorder.clone() as Arc<dyn Notifier>
        ])),
        events,
        engine,
        http: reqwest::Client::new(),
    };

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let addr = format!("http://{}", listener.local_addr()?);
    let rdap = Arc::new(Rdap::default());
    let services = json!({"services": [[["com"], [format!("{addr}/rdap/")]]]});
    let app = Router::new()
        .route(
            "/dns.json",
            get(move || async move { axum::Json(services) }),
        )
        .route("/rdap/domain/ruptime-domexp.com", get(rdap_domain))
        .with_state(rdap.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    let bootstrap = format!("{addr}/dns.json");

    sqlx::query("DELETE FROM domain_expiry WHERE domain = 'ruptime-domexp.com'")
        .execute(&db)
        .await?;
    ruptime_state::set_setting(&db, "domainExpiryNotifyDays", &json!([21, 7, 14])).await?;
    let target = "https://www.ruptime-domexp.com/";
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO monitors (name, type, url) VALUES ('Site', 'http', $1) RETURNING id",
    )
    .bind(target)
    .fetch_one(&db)
    .await?;
    let nid: i64 = sqlx::query_scalar(
        "INSERT INTO notifications (name, provider) VALUES ('rec', 'recorder') RETURNING id",
    )
    .fetch_one(&db)
    .await?;
    sqlx::query("INSERT INTO monitor_notifications (monitor_id, notification_id) VALUES ($1, $2)")
        .bind(id)
        .bind(nid)
        .execute(&db)
        .await?;
    let mut m = Monitor {
        id,
        kind: "http".into(),
        url: Some(target.into()),
        ..Default::default()
    };
    let set_expiry = |days: i64| {
        if let Ok(mut e) = rdap.expiry.lock() {
            *e = Some(Utc::now() + Duration::days(days) + Duration::hours(1));
        }
    };
    let expire_cache = || {
        sqlx::query("UPDATE domain_expiry SET last_check = now() - interval '2 days' WHERE domain = 'ruptime-domexp.com'")
            .execute(&db)
    };
    let hits = || rdap.hits.load(Ordering::SeqCst);

    // Option off: nothing is looked up.
    set_expiry(5);
    handle(&state, &m, &bootstrap).await?;
    assert_eq!(hits(), 0);

    m.config
        .insert("domainExpiryNotification".into(), json!(true));
    handle(&state, &m, &bootstrap).await?;
    assert_eq!(hits(), 1);
    assert_eq!(
        sent(&recorder),
        ["Domain name ruptime-domexp.com will expire in 5 days"]
    );
    let (expiry, error): (Option<DateTime<Utc>>, Option<String>) = sqlx::query_as(
        "SELECT expiry, last_error FROM domain_expiry WHERE domain = 'ruptime-domexp.com'",
    )
    .fetch_one(&db)
    .await?;
    assert!(expiry.is_some_and(|e| (e - Utc::now()).num_days() == 5));
    assert_eq!(error, None);

    // Cached for a day, and the 5-day state was already notified (7 threshold; 14/21 implied).
    handle(&state, &m, &bootstrap).await?;
    assert_eq!((hits(), sent(&recorder).len()), (1, 1));

    // Renewal: refreshed after the cache expires, no notification, history cleared.
    set_expiry(400);
    expire_cache().await?;
    handle(&state, &m, &bootstrap).await?;
    assert_eq!((hits(), sent(&recorder).len()), (2, 1));
    let rows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM notification_sent_history WHERE type = 'domain' AND monitor_id = $1",
    )
    .bind(id)
    .fetch_one(&db)
    .await?;
    assert_eq!(rows, 0);

    // Next cycle notifies again, at the nearest threshold only, and only once.
    set_expiry(10);
    expire_cache().await?;
    handle(&state, &m, &bootstrap).await?;
    expire_cache().await?;
    handle(&state, &m, &bootstrap).await?;
    assert_eq!(hits(), 4);
    assert_eq!(
        sent(&recorder).last().map(String::as_str),
        Some("Domain name ruptime-domexp.com will expire in 10 days")
    );
    assert_eq!(sent(&recorder).len(), 2);

    // An RDAP error keeps the last known expiry (and records the error) instead of NULL for a day.
    rdap.fail.store(true, Ordering::SeqCst);
    expire_cache().await?;
    handle(&state, &m, &bootstrap).await?;
    rdap.fail.store(false, Ordering::SeqCst);
    assert_eq!((hits(), sent(&recorder).len()), (5, 2));
    let (expiry, error): (Option<DateTime<Utc>>, Option<String>) = sqlx::query_as(
        "SELECT expiry, last_error FROM domain_expiry WHERE domain = 'ruptime-domexp.com'",
    )
    .fetch_one(&db)
    .await?;
    assert!(expiry.is_some_and(|e| (e - Utc::now()).num_days() == 10));
    assert!(error.is_some_and(|e| e.contains("500")));

    // No expiry in the RDAP answer: stored as NULL, no notification, still cached for a day
    // (upstream "null expiry without sending NaN").
    if let Ok(mut e) = rdap.expiry.lock() {
        *e = None;
    }
    expire_cache().await?;
    handle(&state, &m, &bootstrap).await?;
    handle(&state, &m, &bootstrap).await?;
    assert_eq!((hits(), sent(&recorder).len()), (6, 2));
    let expiry: Option<DateTime<Utc>> =
        sqlx::query_scalar("SELECT expiry FROM domain_expiry WHERE domain = 'ruptime-domexp.com'")
            .fetch_one(&db)
            .await?;
    assert_eq!(expiry, None);

    // A TLD without an RDAP service is skipped quietly.
    m.url = Some("https://ruptime-domexp.org".into());
    handle(&state, &m, &bootstrap).await?;
    assert_eq!((hits(), sent(&recorder).len()), (6, 2));

    // The api tests may share this database; leave no "recorder" notification behind.
    sqlx::query("DELETE FROM monitors WHERE id = $1")
        .bind(id)
        .execute(&db)
        .await?;
    sqlx::query("DELETE FROM notifications WHERE id = $1")
        .bind(nid)
        .execute(&db)
        .await?;
    Ok(())
}
