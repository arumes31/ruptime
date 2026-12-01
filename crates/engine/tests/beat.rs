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
            _ => anyhow::bail!("boom"),
        }
    }
}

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
            data_dir: ".".into(),
            cookie_secure: false,
        }),
        monitors: Arc::new(MonitorRegistry::from_types([
            Arc::new(Fake("fake")) as Arc<dyn MonitorType>,
            Arc::new(Fake("push")) as Arc<dyn MonitorType>,
        ])),
        notifiers: Arc::new(NotifierRegistry::from_providers([
            recorder.clone() as Arc<dyn Notifier>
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
    assert!(matches!(
        rx.try_recv(),
        Ok(ruptime_core::LiveEvent::Uptime(_))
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

/// `run` starts active monitors, and Stop / Restart control their loops. Uses its own database
/// because `run` starts every active monitor it finds.
#[tokio::test]
async fn run_starts_stops_and_restarts() -> anyhow::Result<()> {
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
    let engine = tokio::spawn(ruptime_engine::run(state, rx));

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
    assert_eq!((b.status, b.retries, b.important), (Status::Down, 0, true));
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
