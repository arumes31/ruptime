//! Beat state machine against Postgres (databases `agent_engine` and `agent_engine_run`; server via TEST_DATABASE_BASE).
use std::sync::{Arc, Mutex};

use ruptime_core::{JsonMap, Monitor, Status};
use ruptime_engine::beat::{LoopState, beat_once};
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::{
    CheckContext, CheckResult, MonitorRegistry, MonitorType, Notifier, NotifierRegistry,
    NotifyContext,
};
use ruptime_state::{AppState, Config};
use serde_json::{Value, json};
use sqlx::PgPool;

/// Result is driven by `config.result`: "up" | "pending" | anything else = Err("boom").
struct Fake(&'static str);

#[async_trait]
impl MonitorType for Fake {
    fn id(&self) -> &'static str {
        self.0
    }
    fn name(&self) -> &'static str {
        "Fake"
    }
    fn supports_conditions(&self) -> bool {
        true
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let mut vars = JsonMap::new();
        vars.insert("record".into(), json!("mx1.example.com"));
        match ctx.monitor.config.get("result").and_then(Value::as_str) {
            Some("up") => {
                let n = ctx
                    .state
                    .as_ref()
                    .and_then(|s| s.get("n"))
                    .and_then(Value::as_i64)
                    .unwrap_or(0);
                Ok(CheckResult {
                    vars,
                    state: Some(json!({"n": n + 1})),
                    ..CheckResult::up("ok", Some(10.0))
                })
            }
            Some("pending") => Ok(CheckResult {
                status: Status::Pending,
                msg: "wait".into(),
                ..Default::default()
            }),
            Some("down") => Ok(CheckResult {
                status: Status::Down,
                msg: "Down".into(),
                ..Default::default()
            }),
            // What the engine put into the context.
            Some("ctx") => Ok(CheckResult::up(
                format!(
                    "children={} paused={} data_dir={} proxy={}",
                    ctx.children.len(),
                    ctx.children_paused,
                    ctx.data_dir,
                    ctx.proxy.is_some()
                ),
                None,
            )),
            Some("body") => Ok(CheckResult {
                response: Some("<html>fine</html>".into()),
                ..CheckResult::up("ok", Some(10.0))
            }),
            Some("fail-body") => Err(ruptime_plugin::CheckFailure {
                msg: "500 - Internal Server Error".into(),
                response: Some("x".repeat(2000)),
                tls: Some(tls_info("AA:01", 5)),
            }
            .into()),
            Some("hostile-text") => Err(ruptime_plugin::CheckFailure {
                msg: format!("bad\0{}", "x".repeat(20_000)),
                response: Some("a\0b".into()),
                tls: None,
            }
            .into()),
            Some("panic") => panic!("driver bug"),
            _ => anyhow::bail!("boom"),
        }
    }
}

/// A leaf expiring in `days` with an intermediate (3 days) and a root (1 day) above it.
fn tls_info(fingerprint: &str, days: i64) -> ruptime_plugin::TlsInfo {
    let cert = |kind: &str, cn: &str, days: i64| ruptime_core::CertInfo {
        cert_type: kind.into(),
        subject: Some(format!("CN={cn}")),
        days_remaining: Some(days),
        ..Default::default()
    };
    ruptime_plugin::TlsInfo {
        valid: true,
        days_remaining: Some(days),
        subject: Some("CN=leaf.example".into()),
        fingerprint256: Some(fingerprint.into()),
        chain: vec![
            cert("server", "leaf.example", days),
            cert("intermediate CA", "R3", 3),
            cert("root CA", "Root X1", 1),
        ],
        ..Default::default()
    }
}

/// Messages, plus (heartbeat response, base URL) of every send.
#[derive(Default)]
struct Recorder(
    Mutex<Vec<String>>,
    Mutex<Vec<(Option<String>, Option<String>)>>,
    Mutex<Vec<serde_json::Value>>,
);

#[async_trait]
impl Notifier for Recorder {
    fn id(&self) -> &'static str {
        "recorder"
    }
    fn name(&self) -> &'static str {
        "Recorder"
    }
    async fn send(&self, _config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let url = ctx.monitor.as_ref().and_then(|m| m.url.as_deref());
        let seen = format!("{} {} {url:?}", ctx.msg, ctx.details);
        anyhow::ensure!(!seen.contains("SECRET"), "login of the monitor URL: {seen}");
        self.0
            .lock()
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .push(ctx.msg.clone());
        self.1.lock().map_err(|e| anyhow::anyhow!("{e}"))?.push((
            ctx.heartbeat.as_ref().and_then(|h| h.response.clone()),
            ctx.base_url.clone(),
        ));
        self.2
            .lock()
            .map_err(|e| anyhow::anyhow!("{e}"))?
            .push(ctx.details.clone());
        Ok("sent".into())
    }
}

/// A provider that always fails, for the retry queue.
struct Failing;

#[async_trait]
impl Notifier for Failing {
    fn id(&self) -> &'static str {
        "failing"
    }
    fn name(&self) -> &'static str {
        "Failing"
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        anyhow::bail!("503 Service Unavailable")
    }
}

async fn setup() -> anyhow::Result<(AppState, Arc<Recorder>)> {
    setup_db("agent_engine").await
}

async fn setup_db(name: &str) -> anyhow::Result<(AppState, Arc<Recorder>)> {
    let base = std::env::var("TEST_DATABASE_BASE")
        .unwrap_or_else(|_| "postgres://postgres:ruptime@localhost:55432".into());
    let url = format!("{base}/{name}");
    // Small pools: many tests run in parallel against one server.
    let db = sqlx::postgres::PgPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await?;
    sqlx::migrate!("../../migrations").run(&db).await?;
    let recorder = Arc::new(Recorder::default());
    let (events, _) = tokio::sync::broadcast::channel(64);
    let (engine, _) = tokio::sync::mpsc::unbounded_channel();
    let state = AppState {
        db,
        config: Arc::new(Config {
            database_url: url,
            host: "127.0.0.1".into(),
            port: 0,
            web_dir: ".".into(),
            data_dir: "test-data".into(),
            cookie_secure: false,
        }),
        monitors: Arc::new(MonitorRegistry::from_types([
            Arc::new(Fake("fake")) as Arc<dyn MonitorType>,
            Arc::new(Fake("push")) as Arc<dyn MonitorType>,
            Arc::new(Fake("group")) as Arc<dyn MonitorType>,
        ])),
        notifiers: Arc::new(NotifierRegistry::from_providers([
            recorder.clone() as Arc<dyn Notifier>,
            Arc::new(Failing) as Arc<dyn Notifier>,
        ])),
        events,
        engine,
        http: reqwest::Client::new(),
    };
    Ok((state, recorder))
}

/// Insert a monitor with an attached recorder notification.
async fn monitor(
    db: &PgPool,
    kind: &str,
    max_retries: i32,
    resend: i32,
    upside_down: bool,
) -> anyhow::Result<Monitor> {
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO monitors (name, type, max_retries, resend_interval, upside_down, interval, retry_interval) VALUES ('Site', $1, $2, $3, $4, 60, 20) RETURNING id",
    )
    .bind(kind)
    .bind(max_retries)
    .bind(resend)
    .bind(upside_down)
    .fetch_one(db)
    .await?;
    let nid: i64 = sqlx::query_scalar(
        "INSERT INTO notifications (name, provider) VALUES ('rec', 'recorder') RETURNING id",
    )
    .fetch_one(db)
    .await?;
    sqlx::query("INSERT INTO monitor_notifications (monitor_id, notification_id) VALUES ($1, $2)")
        .bind(id)
        .bind(nid)
        .execute(db)
        .await?;
    Ok(Monitor {
        id,
        name: "Site".into(),
        kind: kind.into(),
        max_retries,
        resend_interval: resend,
        upside_down,
        interval: 60,
        retry_interval: 20,
        timeout: 5.0,
        ..Default::default()
    })
}

fn set(m: &mut Monitor, result: &str) {
    m.config.insert("result".into(), json!(result));
}

fn sent(r: &Recorder) -> Vec<String> {
    r.0.lock().map(|v| v.clone()).unwrap_or_default()
}

#[tokio::test]
async fn retries_pending_down_resend_and_recovery() -> anyhow::Result<()> {
    let (state, rec) = setup().await?;
    let mut m = monitor(&state.db, "fake", 1, 2, false).await?;
    let mut ls = LoopState::default();
    let mut rx = state.events.subscribe();

    set(&mut m, "err");
    let delay = beat_once(&state, &m, &mut ls).await?;
    let b = ls.prev.clone().unwrap_or_default();
    assert_eq!(
        (b.status, b.retries, b.important, b.msg.as_str()),
        (Status::Pending, 1, true, "boom")
    );
    assert!(
        delay <= std::time::Duration::from_secs(20),
        "retry interval (20 s), not interval (60 s), must be used: {delay:?}"
    );
    assert!(sent(&rec).is_empty(), "first PENDING beat sends nothing");
    assert!(
        matches!(rx.try_recv(), Ok(ruptime_core::LiveEvent::Heartbeat(h)) if h.id == b.id && h.id > 0)
    );
    // Summaries are batched: the next one arrives within the batch interval.
    assert!(matches!(
        tokio::time::timeout(std::time::Duration::from_secs(10), rx.recv()).await,
        Ok(Ok(ruptime_core::LiveEvent::Uptime(_)))
    ));

    beat_once(&state, &m, &mut ls).await?;
    let b = ls.prev.clone().unwrap_or_default();
    assert_eq!(
        (b.status, b.retries, b.important, b.down_count),
        (Status::Down, 2, true, 0)
    );
    assert_eq!(sent(&rec), vec!["[Site] [🔴 Down] boom".to_string()]);

    beat_once(&state, &m, &mut ls).await?;
    let b = ls.prev.clone().unwrap_or_default();
    assert_eq!(
        (b.status, b.important, b.down_count),
        (Status::Down, false, 1)
    );
    assert_eq!(sent(&rec).len(), 1);

    beat_once(&state, &m, &mut ls).await?;
    let b = ls.prev.clone().unwrap_or_default();
    assert_eq!(b.down_count, 0, "resend resets the count");
    assert_eq!(sent(&rec).len(), 2, "resend after 2 DOWN beats");

    set(&mut m, "up");
    beat_once(&state, &m, &mut ls).await?;
    let b = ls.prev.clone().unwrap_or_default();
    assert_eq!(
        (b.status, b.retries, b.important, b.ping),
        (Status::Up, 0, true, Some(10.0))
    );
    assert_eq!(
        sent(&rec).last().map(String::as_str),
        Some("[Site] [✅ Up] ok")
    );
    // The recovery carries the beats before it and the error that opened the outage.
    let details = rec
        .2
        .lock()
        .map(|d| d.last().cloned())
        .ok()
        .flatten()
        .unwrap_or_default();
    assert_eq!(
        details["recent"].as_array().map(Vec::len),
        Some(5),
        "{details}"
    );
    assert_eq!(
        details["recent"][4][2], 1,
        "oldest first, the recovery last"
    );
    assert_eq!(details["firstError"], "boom");

    // Stats: 1 pending + 3 down + 1 up in this minute (unless the minute rolled over mid-test).
    let (up, down): (i32, i32) = sqlx::query_as("SELECT COALESCE(SUM(up),0)::int, COALESCE(SUM(down),0)::int FROM stat_daily WHERE monitor_id = $1")
        .bind(m.id)
        .fetch_one(&state.db)
        .await?;
    assert_eq!((up, down), (1, 4));
    let s = ruptime_engine::uptime::summary(&state.db, m.id).await?;
    assert!((s.uptime_24h - 0.2).abs() < 1e-9, "{s:?}");
    assert_eq!(s.avg_ping_24h, Some(10.0));
    let chart = ruptime_engine::uptime::chart(&state.db, m.id, 1).await?;
    assert_eq!(chart.iter().map(|c| c.up + c.down).sum::<i32>(), 5);

    // A fresh loop state restores retries/down_count from the last stored beat.
    let mut ls2 = LoopState::default();
    set(&mut m, "err");
    beat_once(&state, &m, &mut ls2).await?;
    let b = ls2.prev.clone().unwrap_or_default();
    assert_eq!(
        (b.status, b.retries, b.important),
        (Status::Pending, 1, false)
    );
    Ok(())
}

#[tokio::test]
async fn upside_down_flips() -> anyhow::Result<()> {
    let (state, _) = setup().await?;
    let mut m = monitor(&state.db, "fake", 0, 0, true).await?;
    let mut ls = LoopState::default();
    set(&mut m, "up");
    beat_once(&state, &m, &mut ls).await?;
    let b = ls.prev.clone().unwrap_or_default();
    assert_eq!(
        (b.status, b.msg.as_str(), b.retries),
        (Status::Down, "Flip UP to DOWN", 1)
    );
    set(&mut m, "err");
    beat_once(&state, &m, &mut ls).await?;
    let b = ls.prev.clone().unwrap_or_default();
    assert_eq!(
        (b.status, b.msg.as_str(), b.retries),
        (Status::Up, "boom", 0)
    );
    Ok(())
}

#[tokio::test]
async fn maintenance_status() -> anyhow::Result<()> {
    let (state, rec) = setup().await?;
    let mut m = monitor(&state.db, "fake", 0, 0, false).await?;
    let mid: i64 = sqlx::query_scalar(
        "INSERT INTO maintenance (title, strategy) VALUES ('mt', 'manual') RETURNING id",
    )
    .fetch_one(&state.db)
    .await?;
    sqlx::query("INSERT INTO monitor_maintenance (monitor_id, maintenance_id) VALUES ($1, $2)")
        .bind(m.id)
        .bind(mid)
        .execute(&state.db)
        .await?;
    assert!(ruptime_engine::maintenance::is_under_maintenance(&state.db, m.id).await?);
    let mut ls = LoopState::default();
    set(&mut m, "err");
    beat_once(&state, &m, &mut ls).await?;
    let b = ls.prev.clone().unwrap_or_default();
    assert_eq!(
        (b.status, b.msg.as_str()),
        (Status::Maintenance, "Monitor under maintenance")
    );
    assert!(sent(&rec).is_empty());
    // Maintenance -> DOWN notifies.
    sqlx::query("UPDATE maintenance SET active = false WHERE id = $1")
        .bind(mid)
        .execute(&state.db)
        .await?;
    beat_once(&state, &m, &mut ls).await?;
    assert_eq!(sent(&rec), vec!["[Site] [🔴 Down] boom".to_string()]);
    let maint: i64 = sqlx::query_scalar("SELECT COALESCE(SUM((extras->>'maintenance')::bigint),0)::bigint FROM stat_daily WHERE monitor_id = $1")
        .bind(m.id)
        .fetch_one(&state.db)
        .await?;
    assert_eq!(maint, 1);
    Ok(())
}

#[tokio::test]
async fn group_children_inherit_maintenance() -> anyhow::Result<()> {
    let (state, _) = setup().await?;
    let parent = monitor(&state.db, "fake", 0, 0, false).await?;
    let child = monitor(&state.db, "fake", 0, 0, false).await?;
    sqlx::query("UPDATE monitors SET parent_id = $1 WHERE id = $2")
        .bind(parent.id)
        .bind(child.id)
        .execute(&state.db)
        .await?;
    let mid: i64 = sqlx::query_scalar(
        "INSERT INTO maintenance (title, strategy) VALUES ('mt', 'manual') RETURNING id",
    )
    .fetch_one(&state.db)
    .await?;
    sqlx::query("INSERT INTO monitor_maintenance (monitor_id, maintenance_id) VALUES ($1, $2)")
        .bind(parent.id)
        .bind(mid)
        .execute(&state.db)
        .await?;
    assert!(ruptime_engine::maintenance::is_under_maintenance(&state.db, child.id).await?);
    Ok(())
}

#[tokio::test]
async fn push_ok_stores_nothing() -> anyhow::Result<()> {
    let (state, _) = setup().await?;
    let mut m = monitor(&state.db, "push", 0, 0, false).await?;
    let mut ls = LoopState::default();
    set(&mut m, "up");
    let delay = beat_once(&state, &m, &mut ls).await?;
    assert!(
        delay > std::time::Duration::from_secs(20),
        "push keeps the 60 s interval: {delay:?}"
    );
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM heartbeats WHERE monitor_id = $1")
        .bind(m.id)
        .fetch_one(&state.db)
        .await?;
    assert_eq!(count, 0);
    set(&mut m, "err");
    beat_once(&state, &m, &mut ls).await?;
    let b = ls.prev.clone().unwrap_or_default();
    assert_eq!(
        (b.status, b.duration),
        (Status::Down, 60),
        "first push miss uses the interval as duration"
    );
    Ok(())
}

#[tokio::test]
async fn failed_conditions_mean_down() -> anyhow::Result<()> {
    let (state, _) = setup().await?;
    let mut m = monitor(&state.db, "fake", 0, 0, false).await?;
    set(&mut m, "up");
    m.conditions = json!([{"type": "expression", "andOr": "and", "variable": "record", "operator": "contains", "value": "mx2"}]);
    let mut ls = LoopState::default();
    beat_once(&state, &m, &mut ls).await?;
    let b = ls.prev.clone().unwrap_or_default();
    assert_eq!((b.status, b.msg.as_str()), (Status::Down, "ok"));
    m.conditions = json!([{"type": "expression", "andOr": "and", "variable": "record", "operator": "contains", "value": "mx1"}]);
    beat_once(&state, &m, &mut ls).await?;
    assert_eq!(ls.prev.as_ref().map(|b| b.status), Some(Status::Up));
    // The same arrays stored as JSON text are evaluated too.
    m.conditions = json!(
        r#"[{"type": "expression", "andOr": "and", "variable": "record", "operator": "contains", "value": "mx2"}]"#
    );
    beat_once(&state, &m, &mut ls).await?;
    assert_eq!(ls.prev.as_ref().map(|b| b.status), Some(Status::Down));
    m.conditions = json!(
        r#"[{"type": "expression", "andOr": "and", "variable": "record", "operator": "contains", "value": "mx1"}]"#
    );
    beat_once(&state, &m, &mut ls).await?;
    assert_eq!(ls.prev.as_ref().map(|b| b.status), Some(Status::Up));
    Ok(())
}

#[tokio::test]
async fn unknown_type_is_down() -> anyhow::Result<()> {
    let (state, _) = setup().await?;
    let m = monitor(&state.db, "nope", 0, 0, false).await?;
    let mut ls = LoopState::default();
    beat_once(&state, &m, &mut ls).await?;
    let b = ls.prev.clone().unwrap_or_default();
    assert_eq!(
        (b.status, b.msg.as_str()),
        (Status::Down, "Unknown Monitor Type")
    );
    Ok(())
}

#[tokio::test]
async fn retention_clears_old_rows() -> anyhow::Result<()> {
    let (state, _) = setup().await?;
    let m = monitor(&state.db, "fake", 0, 0, false).await?;
    let db = &state.db;
    // 150 non-important beats two days old: all but the newest 100 go; one important beat 400 days old goes too.
    sqlx::query("INSERT INTO heartbeats (monitor_id, status, time) SELECT $1, 1, now() - interval '2 days' - make_interval(secs => g) FROM generate_series(1, 150) g")
        .bind(m.id)
        .execute(db)
        .await?;
    sqlx::query("INSERT INTO heartbeats (monitor_id, status, time, important) VALUES ($1, 0, now() - interval '400 days', true)").bind(m.id).execute(db).await?;
    let old_day = chrono::Utc::now().timestamp() - 400 * 86400;
    sqlx::query("INSERT INTO stat_daily (monitor_id, timestamp) VALUES ($1, $2)")
        .bind(m.id)
        .bind(old_day)
        .execute(db)
        .await?;
    sqlx::query("INSERT INTO stat_minutely (monitor_id, timestamp) VALUES ($1, $2)")
        .bind(m.id)
        .bind(chrono::Utc::now().timestamp() - 2 * 86400)
        .execute(db)
        .await?;
    ruptime_state::set_setting(db, "keepDataPeriodDays", &json!(365)).await?;
    ruptime_engine::retention::clear_old_data(db).await?;
    let beats: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM heartbeats WHERE monitor_id = $1")
        .bind(m.id)
        .fetch_one(db)
        .await?;
    assert_eq!(beats, 100);
    let stats: i64 = sqlx::query_scalar("SELECT (SELECT COUNT(*) FROM stat_daily WHERE monitor_id = $1) + (SELECT COUNT(*) FROM stat_minutely WHERE monitor_id = $1)")
        .bind(m.id)
        .fetch_one(db)
        .await?;
    assert_eq!(stats, 0);

    // A huge period neither overflows nor fails the job.
    ruptime_state::set_setting(db, "keepDataPeriodDays", &json!(1e15)).await?;
    ruptime_engine::retention::clear_old_data(db).await?;
    ruptime_state::set_setting(db, "keepDataPeriodDays", &json!(365)).await?;
    Ok(())
}

#[tokio::test]
async fn custom_status_is_kept_without_retries() -> anyhow::Result<()> {
    let (state, _) = setup().await?;
    let mut m = monitor(&state.db, "fake", 3, 0, false).await?;
    let mut ls = LoopState::default();
    set(&mut m, "down");
    beat_once(&state, &m, &mut ls).await?;
    let b = ls.prev.clone().unwrap_or_default();
    assert_eq!(
        (b.status, b.msg.as_str(), b.retries),
        (Status::Down, "Down", 0)
    );
    set(&mut m, "pending");
    beat_once(&state, &m, &mut ls).await?;
    let b = ls.prev.clone().unwrap_or_default();
    assert_eq!(
        (b.status, b.msg.as_str(), b.retries),
        (Status::Pending, "wait", 0)
    );
    Ok(())
}

async fn count(db: &PgPool, id: i64) -> anyhow::Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT COUNT(*) FROM heartbeats WHERE monitor_id = $1")
            .bind(id)
            .fetch_one(db)
            .await?,
    )
}

async fn wait_for(db: &PgPool, id: i64, min: i64) -> anyhow::Result<i64> {
    for _ in 0..100 {
        let n = count(db, id).await?;
        if n >= min {
            return Ok(n);
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    anyhow::bail!("monitor {id} did not reach {min} beats")
}

/// The tests that run the whole engine share one database and must not overlap.
static RUN_DB: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn fast_monitor(db: &PgPool, parent: Option<i64>, active: bool) -> anyhow::Result<i64> {
    let m = monitor(db, "fake", 0, 0, false).await?;
    sqlx::query("UPDATE monitors SET interval = 1, config = '{\"result\": \"up\"}', parent_id = $2, active = $3 WHERE id = $1")
        .bind(m.id)
        .bind(parent)
        .bind(active)
        .execute(db)
        .await?;
    Ok(m.id)
}

/// Pausing a group only clears the group's own `active`; the engine stops the subtree. Resuming
/// restarts the descendants that are active themselves, and no others.
#[tokio::test]
async fn group_pause_and_resume_cover_the_subtree() -> anyhow::Result<()> {
    let _guard = RUN_DB.lock().await;
    let (state, _) = setup_db("agent_engine_run").await?;
    let db = state.db.clone();
    sqlx::query("DELETE FROM monitors").execute(&db).await?;
    let group = fast_monitor(&db, None, true).await?;
    let sub = fast_monitor(&db, Some(group), true).await?;
    let child = fast_monitor(&db, Some(sub), true).await?;
    let paused_child = fast_monitor(&db, Some(group), false).await?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let engine = tokio::spawn(ruptime_engine::run_staggered(state, rx, 0..=0));
    let set_active = |id: i64, active: bool| {
        sqlx::query("UPDATE monitors SET active = $2 WHERE id = $1")
            .bind(id)
            .bind(active)
            .execute(&db)
    };
    let pause = std::time::Duration::from_millis(2500);

    wait_for(&db, child, 1).await?;
    set_active(group, false).await?;
    tx.send(ruptime_state::EngineCmd::Stop(group))?;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let (g, s, c) = (
        count(&db, group).await?,
        count(&db, sub).await?,
        count(&db, child).await?,
    );
    tokio::time::sleep(pause).await;
    assert_eq!(
        (
            count(&db, group).await?,
            count(&db, sub).await?,
            count(&db, child).await?
        ),
        (g, s, c),
        "the whole subtree stops with the group"
    );

    set_active(group, true).await?;
    tx.send(ruptime_state::EngineCmd::Restart(group))?;
    wait_for(&db, group, g + 1).await?;
    wait_for(&db, sub, s + 1).await?;
    wait_for(&db, child, c + 1).await?;
    assert_eq!(
        count(&db, paused_child).await?,
        0,
        "a child paused on its own stays paused"
    );

    // Pausing a nested group stops what is below it and nothing else.
    set_active(sub, false).await?;
    tx.send(ruptime_state::EngineCmd::Stop(sub))?;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let (g, c) = (count(&db, group).await?, count(&db, child).await?);
    tokio::time::sleep(pause).await;
    assert_eq!(count(&db, child).await?, c);
    assert!(count(&db, group).await? > g);
    // Restarting the outer group (an edit) does not wake what the inner pause covers.
    tx.send(ruptime_state::EngineCmd::Restart(group))?;
    tokio::time::sleep(pause).await;
    assert_eq!(count(&db, child).await?, c);
    assert_eq!(count(&db, paused_child).await?, 0);
    engine.abort();
    Ok(())
}

/// `run` starts active monitors, and Stop / Restart control their loops. Uses its own database
/// because `run` starts every active monitor it finds.
#[tokio::test]
async fn run_starts_stops_and_restarts() -> anyhow::Result<()> {
    let _guard = RUN_DB.lock().await;
    let (state, _) = setup_db("agent_engine_run").await?;
    let db = state.db.clone();
    sqlx::query("DELETE FROM monitors").execute(&db).await?;
    let m = monitor(&db, "fake", 0, 0, false).await?;
    sqlx::query("UPDATE monitors SET interval = 1, config = '{\"result\": \"up\"}' WHERE id = $1")
        .bind(m.id)
        .execute(&db)
        .await?;
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let st = state.clone();
    let engine = tokio::spawn(ruptime_engine::run_staggered(state, rx, 0..=0));

    wait_for(&db, m.id, 2).await?;
    tx.send(ruptime_state::EngineCmd::Stop(m.id))?;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let stopped = count(&db, m.id).await?;
    tokio::time::sleep(std::time::Duration::from_millis(2500)).await;
    assert_eq!(count(&db, m.id).await?, stopped, "no beats after Stop");

    tx.send(ruptime_state::EngineCmd::Restart(m.id))?;
    wait_for(&db, m.id, stopped + 1).await?;

    // Restart of a paused monitor does not start it.
    tx.send(ruptime_state::EngineCmd::Stop(m.id))?;
    sqlx::query("UPDATE monitors SET active = false WHERE id = $1")
        .bind(m.id)
        .execute(&db)
        .await?;
    tx.send(ruptime_state::EngineCmd::Restart(m.id))?;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let paused = count(&db, m.id).await?;
    tokio::time::sleep(std::time::Duration::from_millis(2000)).await;
    assert_eq!(count(&db, m.id).await?, paused);

    // A running push loop defines the interval window: a second same-status push inside it is not saved.
    let push = monitor(&db, "push", 0, 0, false).await?;
    tx.send(ruptime_state::EngineCmd::Restart(push.id))?;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert!(matches!(
        ruptime_engine::process_push(&st, push.id, Status::Up, "OK".into(), None).await?,
        ruptime_engine::PushOutcome::Stored(_)
    ));
    assert_eq!(
        ruptime_engine::process_push(&st, push.id, Status::Up, "OK".into(), None).await?,
        ruptime_engine::PushOutcome::NotSaved
    );
    engine.abort();
    Ok(())
}

#[tokio::test]
async fn check_state_is_persisted_and_passed_back() -> anyhow::Result<()> {
    let (state, _) = setup().await?;
    let mut m = monitor(&state.db, "fake", 0, 0, false).await?;
    set(&mut m, "up");
    let mut ls = LoopState::default();
    beat_once(&state, &m, &mut ls).await?;
    beat_once(&state, &m, &mut ls).await?;
    let saved: Option<Value> = sqlx::query_scalar("SELECT check_state FROM monitors WHERE id = $1")
        .bind(m.id)
        .fetch_one(&state.db)
        .await?;
    assert_eq!(saved, Some(json!({"n": 2})));
    Ok(())
}

#[tokio::test]
async fn process_push_stores_retries_and_notifies() -> anyhow::Result<()> {
    use ruptime_engine::{PushOutcome, process_push};
    let (state, rec) = setup().await?;
    let m = monitor(&state.db, "push", 1, 0, false).await?;
    let mut rx = state.events.subscribe();

    let PushOutcome::Stored(b) =
        process_push(&state, m.id, Status::Up, "OK".into(), Some(5.0)).await?
    else {
        anyhow::bail!("first push must be stored")
    };
    assert_eq!(
        (b.status, b.important, b.msg.as_str(), b.ping),
        (Status::Up, true, "OK", Some(5.0))
    );
    assert!(sent(&rec).is_empty(), "first UP beat sends nothing");
    assert!(matches!(rx.try_recv(), Ok(ruptime_core::LiveEvent::Heartbeat(h)) if h.id == b.id));

    // Explicit down skips retries.
    let PushOutcome::Stored(b) =
        process_push(&state, m.id, Status::Down, "bad".into(), None).await?
    else {
        anyhow::bail!("stored")
    };
    assert_eq!((b.status, b.retries, b.important), (Status::Down, 2, true));
    // Push notifications are sent detached from the request, after the beat is stored.
    for _ in 0..100 {
        if !sent(&rec).is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert_eq!(sent(&rec), vec!["[Site] [🔴 Down] bad".to_string()]);
    let (up, down): (i32, i32) =
        sqlx::query_as("SELECT up, down FROM stat_daily WHERE monitor_id = $1")
            .bind(m.id)
            .fetch_one(&state.db)
            .await?;
    assert_eq!((up, down), (1, 1));

    sqlx::query("UPDATE monitors SET active = false WHERE id = $1")
        .bind(m.id)
        .execute(&state.db)
        .await?;
    let err = process_push(&state, m.id, Status::Up, "OK".into(), None)
        .await
        .err()
        .map(|e| e.to_string());
    assert_eq!(err.as_deref(), Some("Monitor not found or not active."));
    Ok(())
}

#[tokio::test]
async fn context_has_paused_children_data_dir_and_only_active_proxies() -> anyhow::Result<()> {
    let (state, _) = setup().await?;
    let db = &state.db;
    let mut group = monitor(db, "group", 0, 0, false).await?;
    for active in [true, false, false] {
        let child = monitor(db, "fake", 0, 0, false).await?;
        sqlx::query("UPDATE monitors SET parent_id = $1, active = $2 WHERE id = $3")
            .bind(group.id)
            .bind(active)
            .bind(child.id)
            .execute(db)
            .await?;
    }
    let proxy: i64 = sqlx::query_scalar(
        "INSERT INTO proxies (protocol, host, port) VALUES ('http', 'proxy.local', 3128) RETURNING id",
    )
    .fetch_one(db)
    .await?;
    group.proxy_id = Some(proxy);
    set(&mut group, "ctx");
    let mut ls = LoopState::default();
    beat_once(&state, &group, &mut ls).await?;
    assert_eq!(
        ls.prev.as_ref().map(|b| b.msg.as_str()),
        Some("children=1 paused=2 data_dir=test-data proxy=true")
    );
    sqlx::query("UPDATE proxies SET active = false WHERE id = $1")
        .bind(proxy)
        .execute(db)
        .await?;
    beat_once(&state, &group, &mut ls).await?;
    assert_eq!(
        ls.prev.as_ref().map(|b| b.msg.as_str()),
        Some("children=1 paused=2 data_dir=test-data proxy=false")
    );
    Ok(())
}

async fn stored_response(db: &PgPool, id: i64) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "SELECT response FROM heartbeats WHERE monitor_id = $1 ORDER BY id DESC LIMIT 1",
    )
    .bind(id)
    .fetch_one(db)
    .await?)
}

#[tokio::test]
async fn a_panicking_check_is_down() -> anyhow::Result<()> {
    let (state, rec) = setup().await?;
    let mut m = monitor(&state.db, "fake", 0, 0, false).await?;
    set(&mut m, "panic");
    beat_once(&state, &m, &mut LoopState::default()).await?;
    assert_eq!(
        sent(&rec),
        ["[Site] [🔴 Down] The check crashed, see the server log"]
    );
    Ok(())
}

#[tokio::test]
async fn nul_and_endless_text_from_a_target_still_alert() -> anyhow::Result<()> {
    let (state, rec) = setup().await?;
    let mut m = monitor(&state.db, "fake", 0, 0, false).await?;
    set(&mut m, "hostile-text");
    beat_once(&state, &m, &mut LoopState::default()).await?;
    assert_eq!(
        stored_response(&state.db, m.id).await?.as_deref(),
        Some("a\u{FFFD}b")
    );
    let sends = sent(&rec);
    assert_eq!(sends.len(), 1);
    assert!(sends[0].starts_with("[Site] [🔴 Down] bad\u{FFFD}xxx"));
    assert!(sends[0].chars().count() < 10_100, "cut before it is stored");
    Ok(())
}

#[tokio::test]
async fn responses_are_saved_truncated_and_reach_notifications() -> anyhow::Result<()> {
    let (state, rec) = setup().await?;
    let db = &state.db;
    let mut m = monitor(db, "fake", 0, 0, false).await?;
    let mut ls = LoopState::default();

    // Success bodies are off by default.
    set(&mut m, "body");
    beat_once(&state, &m, &mut ls).await?;
    assert_eq!(stored_response(db, m.id).await?, None);
    m.config.insert("saveResponse".into(), json!(true));
    beat_once(&state, &m, &mut ls).await?;
    assert_eq!(
        stored_response(db, m.id).await?.as_deref(),
        Some("<html>fine</html>")
    );

    // Error bodies are on by default, cut at 1024 characters, and part of the notification's heartbeat.
    set(&mut m, "fail-body");
    beat_once(&state, &m, &mut ls).await?;
    let expected = format!("{}... (truncated)", "x".repeat(1024));
    assert_eq!(stored_response(db, m.id).await?, Some(expected.clone()));
    assert_eq!(
        ls.prev.as_ref().map(|b| b.msg.as_str()),
        Some("500 - Internal Server Error")
    );
    let sends = rec.1.lock().map(|v| v.clone()).unwrap_or_default();
    assert_eq!(sends.last().map(|s| s.0.clone()), Some(Some(expected)));

    m.config.insert("saveErrorResponse".into(), json!(false));
    beat_once(&state, &m, &mut ls).await?;
    assert_eq!(stored_response(db, m.id).await?, None);
    Ok(())
}

#[tokio::test]
async fn failed_check_refreshes_tls_and_notifies_per_certificate() -> anyhow::Result<()> {
    let (state, rec) = setup().await?;
    let db = &state.db;
    let mut m = monitor(db, "fake", 0, 0, false).await?;
    m.expiry_notification = true;
    m.url = Some("https://user:SECRET@leaf.example".into());
    ruptime_state::set_setting(db, "tlsExpiryNotifyDays", &json!([7, 14, 21])).await?;
    ruptime_state::set_setting(db, "primaryBaseURL", &json!("https://status.example")).await?;
    // Upstream never looks at `active` of a notification.
    sqlx::query("UPDATE notifications SET active = false WHERE id IN (SELECT notification_id FROM monitor_notifications WHERE monitor_id = $1)")
        .bind(m.id)
        .execute(db)
        .await?;
    set(&mut m, "fail-body");
    let mut ls = LoopState::default();
    beat_once(&state, &m, &mut ls).await?;

    // TLS info of the failed check is stored, with fingerprint and chain.
    let (fingerprint, chain): (Option<String>, Value) =
        sqlx::query_as("SELECT fingerprint256, chain FROM monitor_tls_info WHERE monitor_id = $1")
            .bind(m.id)
            .fetch_one(db)
            .await?;
    assert_eq!(fingerprint.as_deref(), Some("AA:01"));
    assert_eq!(chain.as_array().map(Vec::len), Some(3));
    let summary = ruptime_engine::uptime::summary(db, m.id).await?;
    assert_eq!(summary.cert_expiry_days, Some(5));
    assert_eq!(summary.cert_chain.len(), 3);
    assert_eq!(summary.cert_chain[1].cert_type, "intermediate CA");

    // One notice for the 7-day threshold (the leaf reaches it first), none for the root; then DOWN.
    assert_eq!(
        sent(&rec),
        vec![
            "[Site][https://leaf.example/] server certificate leaf.example will expire in 5 days"
                .to_string(),
            "[Site] [🔴 Down] 500 - Internal Server Error".to_string(),
        ]
    );
    let sends = rec.1.lock().map(|v| v.clone()).unwrap_or_default();
    assert!(
        sends
            .iter()
            .all(|s| s.1.as_deref() == Some("https://status.example")),
        "expiry sends carry the base URL too: {sends:?}"
    );

    // Same certificate: nothing new. A new fingerprint resets the history.
    beat_once(&state, &m, &mut ls).await?;
    assert_eq!(sent(&rec).len(), 2);
    sqlx::query("UPDATE monitor_tls_info SET fingerprint256 = 'OLD' WHERE monitor_id = $1")
        .bind(m.id)
        .execute(db)
        .await?;
    beat_once(&state, &m, &mut ls).await?;
    assert_eq!(sent(&rec).len(), 3);
    assert!(sent(&rec)[2].contains("server certificate leaf.example"));
    Ok(())
}

#[tokio::test]
async fn empty_window_falls_back_to_coarser_tables() -> anyhow::Result<()> {
    use ruptime_engine::uptime;
    let (state, _) = setup().await?;
    let db = &state.db;
    let m = monitor(db, "fake", 0, 0, false).await?;
    assert_eq!(uptime::summary(db, m.id).await?.uptime_24h, 0.0);
    // Paused for 3 days: retention removed the minutely rows, the hourly ones are still there.
    let old = chrono::Utc::now().timestamp() - 3 * 86400;
    sqlx::query(
        "INSERT INTO stat_hourly (monitor_id, timestamp, up, down, ping) VALUES ($1, $2, 3, 1, 20)",
    )
    .bind(m.id)
    .bind(old - old.rem_euclid(3600))
    .execute(db)
    .await?;
    let s = uptime::summary(db, m.id).await?;
    assert_eq!((s.uptime_24h, s.avg_ping_24h), (0.75, Some(20.0)));
    assert_eq!(uptime::uptime_minutes(db, m.id, 30).await?, 0.75);
    // Daily table is empty: the daily windows have nothing to fall back to.
    assert_eq!(uptime::uptime_days(db, m.id, 7).await?, 0.0);

    // Fresh data wins over the fallback.
    uptime::record(db, m.id, Status::Up, Some(40.0), chrono::Utc::now()).await?;
    assert_eq!(uptime::uptime_minutes(db, m.id, 30).await?, 1.0);
    assert_eq!(uptime::avg_ping_minutes(db, m.id, 30).await?, Some(40.0));
    assert_eq!(uptime::uptime_days(db, m.id, 7).await?, 1.0);
    assert_eq!(uptime::avg_ping_days(db, m.id, 7).await?, Some(40.0));
    // Upstream's limits and messages.
    let err = |r: anyhow::Result<f64>| r.err().map(|e| e.to_string()).unwrap_or_default();
    assert_eq!(
        err(uptime::uptime_minutes(db, m.id, 1441).await),
        "The maximum number of minutes is 1440"
    );
    assert_eq!(
        err(uptime::uptime_days(db, m.id, 366).await),
        "The maximum number of days is 365"
    );
    assert_eq!(
        err(uptime::uptime(db, m.id, 721).await),
        "The maximum number of hours is 720"
    );
    Ok(())
}

/// Badge `h` durations read hourly buckets (upstream `getData(n, "hour")`), not minutely ones.
#[tokio::test]
async fn hour_windows_read_hourly_buckets() -> anyhow::Result<()> {
    use ruptime_engine::uptime;
    let (state, _) = setup().await?;
    let db = &state.db;
    let m = monitor(db, "fake", 0, 0, false).await?;
    let now = chrono::Utc::now();
    uptime::record(db, m.id, Status::Up, Some(10.0), now).await?;
    // A DOWN hour 5 hours ago that only the hourly table still has.
    let old = now.timestamp() - 5 * 3600;
    sqlx::query(
        "INSERT INTO stat_hourly (monitor_id, timestamp, up, down, ping) VALUES ($1, $2, 0, 1, 0)",
    )
    .bind(m.id)
    .bind(old - old.rem_euclid(3600))
    .execute(db)
    .await?;
    assert_eq!(uptime::uptime_minutes(db, m.id, 1440).await?, 1.0);
    assert_eq!(uptime::uptime(db, m.id, 24).await?, 0.5);
    assert_eq!(uptime::uptime(db, m.id, 2).await?, 1.0);
    assert_eq!(uptime::avg_ping(db, m.id, 24).await?, Some(10.0));
    Ok(())
}

#[tokio::test]
async fn push_with_unknown_status_goes_through_retries() -> anyhow::Result<()> {
    use ruptime_engine::{PushOutcome, process_push_with};
    let (state, _) = setup().await?;
    let m = monitor(&state.db, "push", 1, 0, false).await?;
    let push = |explicit| process_push_with(&state, m.id, Status::Down, explicit, "x".into(), None);
    // `status=foo`: DOWN, but not an explicit down -> PENDING first.
    let PushOutcome::Stored(b) = push(false).await? else {
        anyhow::bail!("stored")
    };
    assert_eq!((b.status, b.retries), (Status::Pending, 1));
    let PushOutcome::Stored(b) = push(false).await? else {
        anyhow::bail!("stored")
    };
    assert_eq!(b.status, Status::Down);
    Ok(())
}

#[tokio::test]
async fn push_down_after_explicit_down_does_not_alert_again() -> anyhow::Result<()> {
    use ruptime_engine::{PushOutcome, process_push_with};
    let (state, _) = setup().await?;
    let m = monitor(&state.db, "push", 2, 0, false).await?;
    let push = |explicit| process_push_with(&state, m.id, Status::Down, explicit, "x".into(), None);
    let PushOutcome::Stored(b) = push(true).await? else {
        anyhow::bail!("stored")
    };
    assert!(b.important);
    // Later DOWN beats (e.g. the push timeout) must not go back through PENDING.
    let PushOutcome::Stored(b) = push(false).await? else {
        anyhow::bail!("stored")
    };
    assert_eq!((b.status, b.important), (Status::Down, false));
    Ok(())
}

#[tokio::test]
async fn server_timezone_reads_the_setting() -> anyhow::Result<()> {
    // Own database: the setting is global.
    let (state, _) = setup_db("agent_domexp").await?;
    if std::env::var("TZ").is_ok_and(|tz| tz.parse::<chrono_tz::Tz>().is_ok()) {
        return Ok(()); // env wins; the order itself is unit-tested
    }
    ruptime_state::set_setting(&state.db, "serverTimezone", &json!("Europe/Vienna")).await?;
    assert_eq!(
        ruptime_engine::server_timezone(&state.db).await,
        "Europe/Vienna"
    );
    ruptime_state::set_setting(&state.db, "serverTimezone", &json!("Not/AZone")).await?;
    assert_eq!(ruptime_engine::server_timezone(&state.db).await, "UTC");
    sqlx::query("DELETE FROM settings WHERE key = 'serverTimezone'")
        .execute(&state.db)
        .await?;
    Ok(())
}

#[tokio::test]
async fn flapping_is_reported_once_then_muted_until_stable() -> anyhow::Result<()> {
    let (state, rec) = setup().await?;
    let mut m = monitor(&state.db, "fake", 0, 0, false).await?;
    let mut ls = LoopState::default();
    for r in ["down", "up", "down", "up", "down", "up"] {
        set(&mut m, r);
        beat_once(&state, &m, &mut ls).await?;
    }
    let msgs = sent(&rec);
    assert_eq!(msgs.len(), 4, "{msgs:?}");
    assert!(msgs[3].contains("Flapping: 4 status changes"), "{msgs:?}");
    // Ten quiet minutes later the next beat reports where it settled.
    sqlx::query("UPDATE heartbeats SET time = time - interval '11 minutes' WHERE monitor_id = $1")
        .bind(m.id)
        .execute(&state.db)
        .await?;
    beat_once(&state, &m, &mut ls).await?;
    let msgs = sent(&rec);
    assert_eq!(msgs.len(), 5, "{msgs:?}");
    assert!(
        msgs[4].contains("Stable again after flapping. ok"),
        "{msgs:?}"
    );
    beat_once(&state, &m, &mut ls).await?;
    assert_eq!(sent(&rec).len(), 5, "back to normal: no change, no send");
    Ok(())
}

#[tokio::test]
async fn failed_send_is_queued_for_retry() -> anyhow::Result<()> {
    let (state, _rec) = setup().await?;
    let mut m = monitor(&state.db, "fake", 0, 0, false).await?;
    sqlx::query("UPDATE notifications SET provider = 'failing' WHERE id IN (SELECT notification_id FROM monitor_notifications WHERE monitor_id = $1)")
        .bind(m.id)
        .execute(&state.db)
        .await?;
    set(&mut m, "down");
    beat_once(&state, &m, &mut LoopState::default()).await?;
    let (msg, err, attempts): (String, String, i32) = sqlx::query_as(
        "SELECT msg, last_error, attempts FROM notification_queue WHERE monitor_id = $1",
    )
    .bind(m.id)
    .fetch_one(&state.db)
    .await?;
    assert_eq!(msg, "[Site] [🔴 Down] Down");
    assert!(err.contains("503"), "{err}");
    assert_eq!(attempts, 1);
    Ok(())
}

/// A second recorder channel on `m` with `delay` minutes, config `cfg`; returns its id.
async fn extra_channel(
    db: &PgPool,
    m: &Monitor,
    delay: i32,
    cfg: serde_json::Value,
) -> anyhow::Result<i64> {
    let nid: i64 = sqlx::query_scalar(
        "INSERT INTO notifications (name, provider, config) VALUES ('late', 'recorder', $1) RETURNING id",
    )
    .bind(cfg)
    .fetch_one(db)
    .await?;
    sqlx::query("INSERT INTO monitor_notifications (monitor_id, notification_id, delay_minutes) VALUES ($1, $2, $3)")
        .bind(m.id)
        .bind(nid)
        .bind(delay)
        .execute(db)
        .await?;
    Ok(nid)
}

async fn alerted(db: &PgPool, m: &Monitor, nid: i64) -> anyhow::Result<Option<i64>> {
    Ok(sqlx::query_scalar("SELECT alerted_down_id FROM monitor_notifications WHERE monitor_id = $1 AND notification_id = $2")
        .bind(m.id)
        .bind(nid)
        .fetch_one(db)
        .await?)
}

/// `send_delayed` runs detached: wait until the recorder has `n` messages (or give up after 5 s).
async fn wait_sent(rec: &Recorder, n: usize) -> Vec<String> {
    for _ in 0..100 {
        if sent(rec).len() >= n {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    sent(rec)
}

#[tokio::test]
async fn delayed_channel_escalates_and_only_alerted_channels_get_the_recovery() -> anyhow::Result<()>
{
    let (state, rec) = setup().await?;
    let mut m = monitor(&state.db, "fake", 0, 0, false).await?;
    let late = extra_channel(&state.db, &m, 5, json!({})).await?;
    let mut ls = LoopState::default();
    set(&mut m, "down");
    beat_once(&state, &m, &mut ls).await?;
    assert_eq!(sent(&rec).len(), 1, "only the immediate channel");
    let outage = ls.prev.as_ref().map(|b| b.id);
    // Still down, but not yet 5 minutes.
    beat_once(&state, &m, &mut ls).await?;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(sent(&rec).len(), 1);
    assert_eq!(alerted(&state.db, &m, late).await?, None);
    // Six minutes into the outage the delayed channel is alerted, once.
    sqlx::query("UPDATE heartbeats SET time = time - interval '6 minutes' WHERE monitor_id = $1")
        .bind(m.id)
        .execute(&state.db)
        .await?;
    beat_once(&state, &m, &mut ls).await?;
    let msgs = wait_sent(&rec, 2).await;
    assert_eq!(msgs.len(), 2, "{msgs:?}");
    assert!(msgs[1].contains("(down for 6 min)"), "{msgs:?}");
    // Recorded right after the send, in the same detached task.
    let mut state_now = None;
    for _ in 0..100 {
        state_now = alerted(&state.db, &m, late).await?;
        if state_now.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(state_now, outage);
    beat_once(&state, &m, &mut ls).await?;
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(sent(&rec).len(), 2, "alerted once per outage");
    // The recovery goes to both alerted channels and clears their state.
    set(&mut m, "up");
    beat_once(&state, &m, &mut ls).await?;
    assert_eq!(sent(&rec).len(), 4);
    assert_eq!(alerted(&state.db, &m, late).await?, None);

    // A short outage: the delayed channel never hears of it, not even the recovery.
    set(&mut m, "down");
    beat_once(&state, &m, &mut ls).await?;
    set(&mut m, "up");
    beat_once(&state, &m, &mut ls).await?;
    assert_eq!(sent(&rec).len(), 6, "{:?}", sent(&rec));
    Ok(())
}

#[tokio::test]
async fn delayed_channel_escalates_when_every_down_beat_is_a_resend() -> anyhow::Result<()> {
    let (state, rec) = setup().await?;
    let mut m = monitor(&state.db, "fake", 0, 1, false).await?;
    let late = extra_channel(&state.db, &m, 5, json!({})).await?;
    let mut ls = LoopState::default();
    set(&mut m, "down");
    beat_once(&state, &m, &mut ls).await?;
    assert_eq!(sent(&rec).len(), 1);
    sqlx::query("UPDATE heartbeats SET time = time - interval '6 minutes' WHERE monitor_id = $1")
        .bind(m.id)
        .execute(&state.db)
        .await?;
    // A resend beat: the immediate channel gets the reminder, the delayed one its first alert.
    beat_once(&state, &m, &mut ls).await?;
    let msgs = wait_sent(&rec, 3).await;
    assert_eq!(msgs.len(), 3, "{msgs:?}");
    assert!(
        msgs.iter().any(|s| s.contains("(down for 6 min)")),
        "{msgs:?}"
    );
    let mut got = None;
    for _ in 0..100 {
        got = alerted(&state.db, &m, late).await?;
        if got.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert!(got.is_some(), "delayed channel recorded as alerted");
    Ok(())
}

#[tokio::test]
async fn channel_tag_filter_skips_untagged_monitors() -> anyhow::Result<()> {
    let (state, rec) = setup().await?;
    let mut m = monitor(&state.db, "fake", 0, 0, false).await?;
    sqlx::query("UPDATE notifications SET config = '{\"filterTags\": [\"prod\"]}' WHERE id IN (SELECT notification_id FROM monitor_notifications WHERE monitor_id = $1)")
        .bind(m.id)
        .execute(&state.db)
        .await?;
    set(&mut m, "down");
    beat_once(&state, &m, &mut LoopState::default()).await?;
    assert!(sent(&rec).is_empty(), "monitor has no 'prod' tag");
    Ok(())
}

/// A tick claims every due window of the database: the tests that tick take turns.
static NOTICE_TICKS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn maintenance_notices_go_out_once_before_and_after() -> anyhow::Result<()> {
    let _turn = NOTICE_TICKS.lock().await;
    let (state, rec) = setup().await?;
    let m = monitor(&state.db, "fake", 0, 0, false).await?;
    let now = chrono::Utc::now();
    let mid: i64 = sqlx::query_scalar(
        "INSERT INTO maintenance (title, description, strategy, active, start_date, end_date, notify)
         VALUES ('DB upgrade', 'Short downtime', 'single', true, $1, $2, true) RETURNING id",
    )
    .bind(now + chrono::Duration::minutes(30))
    .bind(now + chrono::Duration::minutes(90))
    .fetch_one(&state.db)
    .await?;
    sqlx::query("INSERT INTO monitor_maintenance (maintenance_id, monitor_id) VALUES ($1, $2)")
        .bind(mid)
        .bind(m.id)
        .execute(&state.db)
        .await?;
    ruptime_engine::maintenance_notices::tick(&state, now).await?;
    ruptime_engine::maintenance_notices::tick(&state, now + chrono::Duration::minutes(1)).await?;
    let msgs = sent(&rec);
    assert_eq!(msgs.len(), 1, "{msgs:?}");
    assert!(
        msgs[0].contains("\"DB upgrade\" starts") && msgs[0].contains("Site"),
        "{msgs:?}"
    );
    let details = rec.2.lock().map(|v| v.clone()).unwrap_or_default();
    assert_eq!(details[0]["kind"], "maintenance-start");
    assert!(
        details[0]["ics"]
            .as_str()
            .is_some_and(|s| s.contains("BEGIN:VEVENT"))
    );
    ruptime_engine::maintenance_notices::tick(&state, now + chrono::Duration::minutes(95)).await?;
    ruptime_engine::maintenance_notices::tick(&state, now + chrono::Duration::minutes(96)).await?;
    let msgs = sent(&rec);
    assert_eq!(msgs.len(), 2, "{msgs:?}");
    assert!(msgs[1].contains("is over"), "{msgs:?}");
    Ok(())
}

/// A window on a group also covers the monitors in nested groups below it: their channels get the notice.
#[tokio::test]
async fn maintenance_notice_reaches_channels_of_nested_group_members() -> anyhow::Result<()> {
    let _turn = NOTICE_TICKS.lock().await;
    let (state, rec) = setup().await?;
    let db = &state.db;
    let mut ids = vec![];
    for name in ["Outer", "Inner"] {
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO monitors (name, type, parent_id) VALUES ($1, 'group', $2) RETURNING id",
        )
        .bind(name)
        .bind(ids.last().copied())
        .fetch_one(db)
        .await?;
        ids.push(id);
    }
    // The only channel hangs on a leaf two groups down; a second leaf shares it (one notice, not two).
    let leaf = monitor(db, "fake", 0, 0, false).await?;
    let twin: i64 = sqlx::query_scalar(
        "INSERT INTO monitors (name, type, parent_id) VALUES ('Twin', 'fake', $1) RETURNING id",
    )
    .bind(ids[1])
    .fetch_one(db)
    .await?;
    sqlx::query("UPDATE monitors SET parent_id = $1 WHERE id = $2")
        .bind(ids[1])
        .bind(leaf.id)
        .execute(db)
        .await?;
    sqlx::query(
        "INSERT INTO monitor_notifications (monitor_id, notification_id)
         SELECT $1, notification_id FROM monitor_notifications WHERE monitor_id = $2",
    )
    .bind(twin)
    .bind(leaf.id)
    .execute(db)
    .await?;
    let now = chrono::Utc::now();
    let mid: i64 = sqlx::query_scalar(
        "INSERT INTO maintenance (title, strategy, active, start_date, end_date, notify)
         VALUES ('Rack move', 'single', true, $1, $2, true) RETURNING id",
    )
    .bind(now + chrono::Duration::minutes(30))
    .bind(now + chrono::Duration::minutes(90))
    .fetch_one(db)
    .await?;
    sqlx::query("INSERT INTO monitor_maintenance (maintenance_id, monitor_id) VALUES ($1, $2)")
        .bind(mid)
        .bind(ids[0])
        .execute(db)
        .await?;
    ruptime_engine::maintenance_notices::tick(&state, now).await?;
    let msgs = sent(&rec);
    assert_eq!(msgs.len(), 1, "{msgs:?}");
    assert!(
        msgs[0].contains("\"Rack move\" starts") && msgs[0].contains("Outer"),
        "{msgs:?}"
    );
    // Leave nothing for the other test's ticks.
    sqlx::query("DELETE FROM maintenance WHERE id = $1")
        .bind(mid)
        .execute(db)
        .await?;
    Ok(())
}
