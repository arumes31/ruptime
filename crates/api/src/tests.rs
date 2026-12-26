//! Integration tests against Postgres (DATABASE_URL or postgres://postgres:ruptime@localhost:55432/agent_api).
//! Routes run with an auth extractor that always passes; one test checks the production router rejects anonymous calls.
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{Request, StatusCode};
use ruptime_core::{JsonMap, LiveEvent, Status};
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::{
    CheckContext, CheckResult, MonitorRegistry, MonitorType, Notifier, NotifierRegistry,
    NotifyContext,
};
use ruptime_state::{AppState, Config, EngineCmd};
use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast, mpsc};
use tower::ServiceExt;

/// Tests share one database and some wipe global tables, so they run one at a time.
static LOCK: Mutex<()> = Mutex::const_new(());

struct NoAuth;

impl FromRequestParts<AppState> for NoAuth {
    type Rejection = StatusCode;
    async fn from_request_parts(_: &mut Parts, _: &AppState) -> Result<Self, StatusCode> {
        Ok(NoAuth)
    }
}

impl crate::Auth for NoAuth {}

struct Dummy(&'static str);

#[async_trait]
impl MonitorType for Dummy {
    fn id(&self) -> &'static str {
        self.0
    }
    fn name(&self) -> &'static str {
        self.0
    }
    fn fields(&self) -> Vec<ruptime_core::Field> {
        vec![ruptime_core::Field::password("basic_auth_pass", "Password")]
    }
    async fn check(&self, _: &CheckContext) -> anyhow::Result<CheckResult> {
        Ok(CheckResult::up("ok", None))
    }
}

struct Echo;

#[async_trait]
impl Notifier for Echo {
    fn id(&self) -> &'static str {
        "echo"
    }
    fn name(&self) -> &'static str {
        "Echo"
    }
    async fn send(&self, _: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        Ok(format!("sent: {}", ctx.msg))
    }
}

struct Ctx {
    app: Router,
    state: AppState,
    engine: mpsc::UnboundedReceiver<EngineCmd>,
    events: broadcast::Receiver<LiveEvent>,
}

impl Ctx {
    async fn call(&self, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
        call(&self.app, method, uri, body).await
    }
    fn commands(&mut self) -> Vec<EngineCmd> {
        std::iter::from_fn(|| self.engine.try_recv().ok()).collect()
    }
    fn events(&mut self) -> Vec<LiveEvent> {
        std::iter::from_fn(|| self.events.try_recv().ok()).collect()
    }
}

async fn call(app: &Router, method: &str, uri: &str, body: Option<Value>) -> (StatusCode, Value) {
    let req = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json")
        .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
        .expect("request");
    let res = app.clone().oneshot(req).await.expect("response");
    let status = res.status();
    let bytes = axum::body::to_bytes(res.into_body(), usize::MAX)
        .await
        .expect("body");
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or(Value::Null)
    };
    (status, value)
}

async fn setup() -> Ctx {
    let url = std::env::var("DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:ruptime@localhost:55432/agent_api".into());
    let db = ruptime_state::connect(&url)
        .await
        .expect("connect + migrate");
    let (events, events_rx) = broadcast::channel(1024);
    let (engine_tx, engine) = mpsc::unbounded_channel();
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
            Arc::new(Dummy("http")) as Arc<dyn MonitorType>,
            Arc::new(Dummy("push")),
            Arc::new(Dummy("group")),
            Arc::new(Dummy("ping")),
            Arc::new(Dummy("pm2")),
        ])),
        notifiers: Arc::new(NotifierRegistry::from_providers([
            Arc::new(Echo) as Arc<dyn Notifier>
        ])),
        events,
        engine: engine_tx,
        http: reqwest::Client::new(),
    };
    let app = crate::routes::<NoAuth>().with_state(state.clone());
    Ctx {
        app,
        state,
        engine,
        events: events_rx,
    }
}

fn unique(prefix: &str) -> String {
    format!("{prefix}-{}", crate::gen_secret(8).to_lowercase())
}

#[tokio::test]
async fn production_router_requires_auth() {
    let _g = LOCK.lock().await;
    let ctx = setup().await;
    let app = crate::router().with_state(ctx.state.clone());
    let (status, _) = call(&app, "GET", "/api/monitors", None).await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
}

#[test]
fn slug_rules_match_upstream() {
    for ok in ["a", "abc-123", "A-b-C"] {
        assert!(crate::status_pages::check_slug(ok).is_ok(), "{ok}");
    }
    for bad in ["", " ", "-a", "a-", "a--b", "a_b", "a b", "ä"] {
        assert!(crate::status_pages::check_slug(bad).is_err(), "{bad}");
    }
}

#[test]
fn gen_secret_uses_upstream_alphabet() {
    let s = crate::gen_secret(32);
    assert_eq!(s.len(), 32);
    assert!(s.chars().all(|c| c.is_ascii_alphanumeric()));
}

#[tokio::test]
async fn monitor_crud_validation_and_side_effects() {
    let _g = LOCK.lock().await;
    let mut ctx = setup().await;
    let name = unique("mon");

    let (st, err) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": name, "interval": 0})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(err["error"], "Interval cannot be less than 1 seconds");
    let (st, _) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": name, "type": "nope"})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = ctx
        .call("POST", "/api/monitors", Some(json!({"name": "  "})))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": name, "notification_ids": [i64::MAX]})),
        )
        .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "unknown notification id is a validation error"
    );
    ctx.commands();

    let (st, m) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": name, "url": "https://example.com"})),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{m}");
    let id = m["id"].as_i64().expect("id");
    assert_eq!(ctx.commands(), vec![EngineCmd::Restart(id)]);
    assert!(
        ctx.events()
            .iter()
            .any(|e| matches!(e, LiveEvent::MonitorChanged(m) if m.id == id))
    );

    let (_, push) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": unique("push"), "type": "push"})),
        )
        .await;
    assert_eq!(push["push_token"].as_str().map(str::len), Some(32));

    let (_, tag) = ctx
        .call(
            "POST",
            "/api/tags",
            Some(json!({"name": unique("tag"), "color": "#fff"})),
        )
        .await;
    let (_, notif) = ctx
        .call(
            "POST",
            "/api/notifications",
            Some(json!({"name": unique("n"), "provider": "echo", "active": true})),
        )
        .await;
    ctx.commands();
    let mut edit = m.clone();
    edit["name"] = json!(format!("{name}-edited"));
    edit["active"] = json!(false); // ignored: edit keeps the active state
    edit["notification_ids"] = json!([notif["id"]]);
    edit["tags"] = json!([{"tag_id": tag["id"], "value": "v1"}]);
    let (st, m2) = ctx
        .call("PUT", &format!("/api/monitors/{id}"), Some(edit))
        .await;
    assert_eq!(st, StatusCode::OK, "{m2}");
    assert_eq!(m2["active"], true);
    assert_eq!(m2["notification_ids"], json!([notif["id"]]));
    assert!(m2.get("notification_delays").is_none(), "no delay: omitted");
    // Per-link delay (escalation) round-trips; out of range is refused.
    let mut delayed = m2.clone();
    delayed["notification_delays"] = json!({ notif["id"].to_string(): 15 });
    let (st, m3) = ctx
        .call("PUT", &format!("/api/monitors/{id}"), Some(delayed.clone()))
        .await;
    assert_eq!(st, StatusCode::OK, "{m3}");
    assert_eq!(m3["notification_delays"][notif["id"].to_string()], 15);
    delayed["notification_delays"] = json!({ notif["id"].to_string(): 20000 });
    let (st, _) = ctx
        .call("PUT", &format!("/api/monitors/{id}"), Some(delayed))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(m2["tags"][0]["name"], tag["name"]);
    assert_eq!(m2["tags"][0]["value"], "v1");
    // The edit and the delayed edit; the refused one restarts nothing.
    assert_eq!(
        ctx.commands(),
        vec![EngineCmd::Restart(id), EngineCmd::Restart(id)]
    );

    let (st, _) = ctx
        .call("POST", &format!("/api/monitors/{id}/pause"), None)
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert_eq!(ctx.commands(), vec![EngineCmd::Stop(id)]);
    let (_, m3) = ctx.call("GET", &format!("/api/monitors/{id}"), None).await;
    assert_eq!(m3["active"], false);
    ctx.call("POST", &format!("/api/monitors/{id}/resume"), None)
        .await;
    assert_eq!(ctx.commands(), vec![EngineCmd::Restart(id)]);

    let (st, _) = ctx
        .call("DELETE", &format!("/api/monitors/{id}"), None)
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    assert_eq!(ctx.commands(), vec![EngineCmd::Stop(id)]);
    assert!(
        ctx.events()
            .iter()
            .any(|e| matches!(e, LiveEvent::MonitorDeleted { id: d } if *d == id))
    );
    let (st, _) = ctx.call("GET", &format!("/api/monitors/{id}"), None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
    let (st, _) = ctx
        .call("POST", &format!("/api/monitors/{id}/pause"), None)
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn group_parent_cycles_and_delete_modes() {
    let _g = LOCK.lock().await;
    let mut ctx = setup().await;
    let (_, group) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": unique("g"), "type": "group"})),
        )
        .await;
    let gid = group["id"].as_i64().expect("group id");
    let (_, child) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": unique("c"), "type": "group", "parent_id": gid})),
        )
        .await;
    let cid = child["id"].as_i64().expect("child id");
    let (_, leaf) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": unique("l"), "parent_id": cid})),
        )
        .await;
    let lid = leaf["id"].as_i64().expect("leaf id");

    let mut g = group.clone();
    g["parent_id"] = json!(lid);
    let (st, err) = ctx
        .call("PUT", &format!("/api/monitors/{gid}"), Some(g.clone()))
        .await;
    assert_eq!(
        (st, err["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("Invalid Monitor Group"))
    );
    g["parent_id"] = json!(gid);
    let (st, _) = ctx
        .call("PUT", &format!("/api/monitors/{gid}"), Some(g))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    // Turning the middle group into a plain monitor releases its children.
    let mut c = child.clone();
    c["type"] = json!("http");
    ctx.call("PUT", &format!("/api/monitors/{cid}"), Some(c))
        .await;
    let (_, leaf) = ctx.call("GET", &format!("/api/monitors/{lid}"), None).await;
    assert_eq!(leaf["parent_id"], Value::Null);

    // Delete group without children: child is unlinked. With delete_children: subtree goes.
    let (_, g2) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": unique("g2"), "type": "group"})),
        )
        .await;
    let g2id = g2["id"].as_i64().expect("id");
    let (_, k) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": unique("k"), "parent_id": g2id})),
        )
        .await;
    ctx.call("DELETE", &format!("/api/monitors/{g2id}"), None)
        .await;
    let (_, k) = ctx
        .call("GET", &format!("/api/monitors/{}", k["id"]), None)
        .await;
    assert_eq!(k["parent_id"], Value::Null);

    let (_, k2) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": unique("k2"), "parent_id": gid})),
        )
        .await;
    ctx.commands();
    let (st, _) = ctx
        .call(
            "DELETE",
            &format!("/api/monitors/{gid}?delete_children=true"),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let k2id = k2["id"].as_i64().expect("id");
    assert!(ctx.commands().contains(&EngineCmd::Stop(k2id)));
    let (st, _) = ctx
        .call("GET", &format!("/api/monitors/{k2id}"), None)
        .await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn heartbeat_queries_and_clearing() {
    let _g = LOCK.lock().await;
    let mut ctx = setup().await;
    let (_, m) = ctx
        .call("POST", "/api/monitors", Some(json!({"name": unique("hb")})))
        .await;
    let id = m["id"].as_i64().expect("id");
    for i in 0..5 {
        sqlx::query(
            "INSERT INTO heartbeats (monitor_id, status, msg, time, important) VALUES ($1, $2, 'm', now() - make_interval(mins => $3), $4)",
        )
        .bind(id)
        .bind((i % 2) as i16)
        .bind(i)
        .bind(i < 3)
        .execute(&ctx.state.db)
        .await
        .expect("insert beat");
    }
    let (_, beats) = ctx
        .call(
            "GET",
            &format!("/api/monitors/{id}/heartbeats?limit=2"),
            None,
        )
        .await;
    let beats = beats.as_array().expect("array");
    assert_eq!(beats.len(), 2);
    assert!(
        beats[0]["time"].as_str() > beats[1]["time"].as_str(),
        "newest first"
    );

    let (_, page) = ctx
        .call(
            "GET",
            &format!("/api/monitors/{id}/important-heartbeats?page=2&per_page=2"),
            None,
        )
        .await;
    assert_eq!(page["total"], 3);
    assert_eq!(page["items"].as_array().map(Vec::len), Some(1));

    let (_, latest) = ctx
        .call("GET", "/api/heartbeats/latest?limit=3", None)
        .await;
    let mine = latest[id.to_string()].as_array().expect("monitor beats");
    assert_eq!(mine.len(), 3);
    assert!(
        mine[0]["time"].as_str() < mine[2]["time"].as_str(),
        "oldest first"
    );
    // Dashboard event filters: status, group (a plain monitor is its own group), period.
    let (_, down) = ctx
        .call(
            "GET",
            &format!("/api/important-heartbeats?status=0&group={id}"),
            None,
        )
        .await;
    assert_eq!(down["total"], 2);
    let (_, both) = ctx
        .call(
            "GET",
            &format!("/api/important-heartbeats?status=0,1&group={id}&hours=1"),
            None,
        )
        .await;
    assert_eq!(both["total"], 3);
    let (st, _) = ctx
        .call("GET", "/api/important-heartbeats?status=x", None)
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, ins) = ctx.call("GET", "/api/dashboard/insights", None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        ins["statusHourAgo"]["down"].is_i64()
            && ins["flapping"].is_array()
            && ins["domains"].is_array()
    );
    // Its beats are all recent, so it counts with its current status instead of being left out.
    let h = &ins["statusHourAgo"];
    let counted: i64 = ["down", "up", "pending", "maintenance"]
        .iter()
        .map(|k| h[k].as_i64().unwrap_or(0))
        .sum();
    assert!(counted >= 1, "{h}");
    let (_, health) = ctx.call("GET", "/api/engine/health", None).await;
    assert!(health["notificationQueue"].is_i64() && health["checksPerMinute"].is_u64());
    // The web UI's compact form: same beats, no monitor id, default fields left out.
    let (_, slim) = ctx
        .call("GET", "/api/heartbeats/latest?limit=3&compact=true", None)
        .await;
    let slim = slim[id.to_string()].as_array().expect("compact beats");
    assert_eq!(slim.len(), 3);
    assert_eq!(slim[2]["id"], mine[2]["id"]);
    assert_eq!(slim[2]["time"], mine[2]["time"]);
    assert!(slim[2].get("monitor_id").is_none());

    ctx.call("DELETE", &format!("/api/monitors/{id}/events"), None)
        .await;
    let (_, page) = ctx
        .call(
            "GET",
            &format!("/api/monitors/{id}/important-heartbeats"),
            None,
        )
        .await;
    assert_eq!(page["total"], 0);

    ctx.commands();
    ctx.call("DELETE", &format!("/api/monitors/{id}/heartbeats"), None)
        .await;
    assert_eq!(ctx.commands(), vec![EngineCmd::Restart(id)]);
    let (_, beats) = ctx
        .call("GET", &format!("/api/monitors/{id}/heartbeats"), None)
        .await;
    assert_eq!(beats, json!([]));

    let (st, _) = ctx
        .call("GET", &format!("/api/monitors/{id}/chart?hours=0"), None)
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    // Percentiles come from the raw beats of each bucket.
    let at = chrono::Utc::now() - chrono::Duration::minutes(5);
    let at = at - chrono::Duration::seconds(at.timestamp() % 60);
    for ping in [10.0, 20.0, 30.0] {
        ruptime_engine::uptime::record(&ctx.state.db, id, Status::Up, Some(ping), at)
            .await
            .expect("record");
        sqlx::query("INSERT INTO heartbeats (monitor_id, status, msg, time, ping) VALUES ($1, 1, '', $2, $3)")
            .bind(id)
            .bind(at)
            .bind(ping)
            .execute(&ctx.state.db)
            .await
            .expect("beat");
    }
    let (_, pts) = ctx
        .call("GET", &format!("/api/monitors/{id}/chart?hours=1"), None)
        .await;
    let pt = pts
        .as_array()
        .and_then(|a| a.iter().find(|p| p["timestamp"] == at.timestamp()))
        .expect("bucket");
    assert_eq!(
        (pt["ping_p50"].as_f64(), pt["ping_p5"].as_f64()),
        (Some(20.0), Some(11.0))
    );
    let (st, last_week) = ctx
        .call(
            "GET",
            &format!("/api/monitors/{id}/chart?hours=1&shift=168"),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        last_week
            .as_array()
            .is_some_and(|a| a.iter().all(|p| p["ping"].is_null()))
    );
    let (st, _) = ctx
        .call(
            "GET",
            &format!("/api/monitors/{id}/chart?hours=1&shift=-1"),
            None,
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = ctx
        .call("GET", &format!("/api/monitors/{id}/uptime"), None)
        .await;
    assert_eq!(st, StatusCode::OK);
    let (st, _) = ctx.call("DELETE", "/api/statistics", None).await;
    assert_eq!(st, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn notifications_apply_existing_and_test() {
    let _g = LOCK.lock().await;
    let mut ctx = setup().await;
    let (_, m) = ctx
        .call("POST", "/api/monitors", Some(json!({"name": unique("nm")})))
        .await;
    let (st, _) = ctx
        .call(
            "POST",
            "/api/notifications",
            Some(json!({"name": "x", "provider": "nope"})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let name = unique("notif");
    let (st, n) = ctx
        .call(
            "POST",
            "/api/notifications",
            Some(json!({"name": name, "provider": "echo", "apply_existing": true})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert!(n.get("apply_existing").is_none());
    assert!(ctx.events().contains(&LiveEvent::NotificationsChanged));
    let (_, m) = ctx
        .call("GET", &format!("/api/monitors/{}", m["id"]), None)
        .await;
    assert!(
        m["notification_ids"]
            .as_array()
            .expect("ids")
            .contains(&n["id"])
    );

    let (st, msg) = ctx
        .call(
            "POST",
            "/api/notifications/test",
            Some(json!({"name": name, "provider": "echo"})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(msg["msg"], format!("sent: {name} Testing"));

    let uri = format!("/api/notifications/{}", n["id"]);
    assert_eq!(
        ctx.call("DELETE", &uri, None).await.0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        ctx.call("DELETE", &uri, None).await.0,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        ctx.call("PUT", &uri, Some(json!({"name": "a", "provider": "echo"})))
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn proxies_default_and_apply_existing() {
    let _g = LOCK.lock().await;
    let mut ctx = setup().await;
    let (st, err) = ctx
        .call(
            "POST",
            "/api/proxies",
            Some(json!({"protocol": "ftp", "host": "h", "port": 1})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(
        err["error"]
            .as_str()
            .is_some_and(|e| e.starts_with("Unsupported proxy protocol"))
    );
    let (_, m) = ctx
        .call("POST", "/api/monitors", Some(json!({"name": unique("pm")})))
        .await;
    let mid = m["id"].as_i64().expect("id");
    let (_, p1) = ctx
        .call(
            "POST",
            "/api/proxies",
            Some(json!({"protocol": "http", "host": "a", "port": 8080, "is_default": true})),
        )
        .await;
    ctx.commands();
    let (_, p2) = ctx
        .call(
            "POST",
            "/api/proxies",
            Some(json!({"protocol": "socks5", "host": "b", "port": 1080, "is_default": true, "apply_existing": true})),
        )
        .await;
    assert!(ctx.commands().contains(&EngineCmd::Restart(mid)));
    let (_, list) = ctx.call("GET", "/api/proxies", None).await;
    let defaults: Vec<&Value> = list
        .as_array()
        .expect("list")
        .iter()
        .filter(|p| p["is_default"] == true)
        .collect();
    assert_eq!(defaults.len(), 1);
    assert_eq!(defaults[0]["id"], p2["id"]);
    let (_, m) = ctx.call("GET", &format!("/api/monitors/{mid}"), None).await;
    assert_eq!(m["proxy_id"], p2["id"]);

    ctx.call("DELETE", &format!("/api/proxies/{}", p2["id"]), None)
        .await;
    let (_, m) = ctx.call("GET", &format!("/api/monitors/{mid}"), None).await;
    assert_eq!(m["proxy_id"], Value::Null);
    assert_eq!(
        ctx.call("DELETE", &format!("/api/proxies/{}", p2["id"]), None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    ctx.call("DELETE", &format!("/api/proxies/{}", p1["id"]), None)
        .await;
}

#[tokio::test]
async fn docker_host_test_over_tcp() {
    let _g = LOCK.lock().await;
    let ctx = setup().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    let fake = Router::new().route(
        "/containers/json",
        axum::routing::get(|| async { axum::Json(json!([{"Id": "1", "ImageID": "sha256:x"}])) }),
    );
    tokio::spawn(async move { axum::serve(listener, fake).await });
    let host = json!({"name": "d", "docker_type": "tcp", "docker_daemon": format!("tcp://{addr}")});
    let (st, msg) = ctx.call("POST", "/api/docker-hosts/test", Some(host)).await;
    assert_eq!(st, StatusCode::OK, "{msg}");
    assert_eq!(
        msg["msg"],
        "Connected Successfully. Amount of containers: 1"
    );
    let (st, _) = ctx
        .call(
            "POST",
            "/api/docker-hosts",
            Some(json!({"name": "d", "docker_type": "x", "docker_daemon": "y"})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = ctx
        .call(
            "POST",
            "/api/remote-browsers/test",
            Some(json!({"name": "b", "url": "http://x"})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn maintenance_validation_and_engine_signal() {
    let _g = LOCK.lock().await;
    let mut ctx = setup().await;
    let (st, _) = ctx
        .call(
            "POST",
            "/api/maintenance",
            Some(json!({"title": "t", "strategy": "cron", "cron": "bad", "duration": 5})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = ctx
        .call(
            "POST",
            "/api/maintenance",
            Some(json!({"title": "t", "strategy": "manual", "timezone": "Mars/Base"})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (st, _) = ctx
        .call(
            "POST",
            "/api/maintenance",
            Some(json!({"title": "t", "strategy": "recurring-weekday", "start_time": "25:00", "end_time": "01:00"})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);

    let (_, m) = ctx
        .call("POST", "/api/monitors", Some(json!({"name": unique("mm")})))
        .await;
    ctx.commands();
    let body = json!({"title": unique("maint"), "strategy": "cron", "cron": "0 3 * * *", "duration": 60,
        "timezone": "Europe/Berlin", "active": true, "monitor_ids": [m["id"]]});
    let (st, mt) = ctx.call("POST", "/api/maintenance", Some(body)).await;
    assert_eq!(st, StatusCode::OK, "{mt}");
    assert_eq!(mt["monitor_ids"], json!([m["id"]]));
    assert!(!mt["status"].as_str().unwrap_or_default().is_empty());
    assert_eq!(ctx.commands(), vec![EngineCmd::MaintenanceChanged]);
    let id = mt["id"].as_i64().expect("id");
    ctx.call("POST", &format!("/api/maintenance/{id}/pause"), None)
        .await;
    let (_, mt) = ctx
        .call("GET", &format!("/api/maintenance/{id}"), None)
        .await;
    assert_eq!(mt["active"], false);
    assert_eq!(
        ctx.call("DELETE", &format!("/api/maintenance/{id}"), None)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        ctx.call("GET", &format!("/api/maintenance/{id}"), None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
}

#[tokio::test]
async fn status_pages_groups_domains_and_incidents() {
    let _g = LOCK.lock().await;
    let ctx = setup().await;
    let (st, _) = ctx
        .call(
            "POST",
            "/api/status-pages",
            Some(json!({"slug": "bad slug", "title": "t"})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let slug = unique("sp");
    let (st, sp) = ctx
        .call(
            "POST",
            "/api/status-pages",
            Some(json!({"slug": slug.to_uppercase(), "title": "Page"})),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{sp}");
    assert_eq!(sp["slug"], slug, "slug is lower-cased");
    let (st, _) = ctx
        .call(
            "POST",
            "/api/status-pages",
            Some(json!({"slug": slug, "title": "Page"})),
        )
        .await;
    assert_eq!(st, StatusCode::CONFLICT);
    let other = unique("sp");
    ctx.call(
        "POST",
        "/api/status-pages",
        Some(json!({"slug": other, "title": "Other"})),
    )
    .await;

    let (_, m) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": unique("spm")})),
        )
        .await;
    let domain = format!("{}.example.com", unique("d"));
    let mut page = sp.clone();
    page["domain_names"] = json!([domain.to_uppercase(), " "]);
    page["groups"] = json!([{"name": "G1", "monitors": [{"monitor_id": m["id"], "send_url": true}]}, {"name": "G2"}]);
    let (st, saved) = ctx
        .call(
            "PUT",
            &format!("/api/status-pages/{slug}"),
            Some(page.clone()),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{saved}");
    assert_eq!(saved["domain_names"], json!([domain]));
    assert_eq!(saved["groups"].as_array().map(Vec::len), Some(2));
    assert_eq!(saved["groups"][0]["monitors"][0]["monitor_id"], m["id"]);

    // Re-save keeping only G2 (by id): G1 is removed.
    page["groups"] = json!([saved["groups"][1]]);
    let (_, saved2) = ctx
        .call(
            "PUT",
            &format!("/api/status-pages/{slug}"),
            Some(page.clone()),
        )
        .await;
    assert_eq!(saved2["groups"].as_array().map(Vec::len), Some(1));
    assert_eq!(saved2["groups"][0]["id"], saved["groups"][1]["id"]);

    // The domain moves to the other page.
    let (_, mut o) = ctx
        .call("GET", &format!("/api/status-pages/{other}"), None)
        .await;
    o["domain_names"] = json!([domain]);
    ctx.call("PUT", &format!("/api/status-pages/{other}"), Some(o))
        .await;
    let (_, p) = ctx
        .call("GET", &format!("/api/status-pages/{slug}"), None)
        .await;
    assert_eq!(p["domain_names"], json!([]));

    // A renamed slug is lower-cased like a new one.
    let renamed = unique("spr");
    let (_, mut o) = ctx
        .call("GET", &format!("/api/status-pages/{other}"), None)
        .await;
    o["slug"] = json!(renamed.to_uppercase());
    let (st, r) = ctx
        .call("PUT", &format!("/api/status-pages/{other}"), Some(o))
        .await;
    assert_eq!((st, &r["slug"]), (StatusCode::OK, &json!(renamed)), "{r}");
    let other = renamed;

    // Theme presets and accent colour.
    let (_, mut o) = ctx
        .call("GET", &format!("/api/status-pages/{other}"), None)
        .await;
    o["theme"] = json!("contrast");
    o["accent_color"] = json!("#1A2b3c");
    let (st, r) = ctx
        .call(
            "PUT",
            &format!("/api/status-pages/{other}"),
            Some(o.clone()),
        )
        .await;
    assert_eq!(
        (st, &r["accent_color"], &r["theme"]),
        (StatusCode::OK, &json!("#1A2b3c"), &json!("contrast")),
        "{r}"
    );
    let mut b = o.clone();
    b["accent_color"] = json!("red;x:y");
    let (st, _) = ctx
        .call("PUT", &format!("/api/status-pages/{other}"), Some(b))
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let mut b = o.clone();
    b["theme"] = json!("neon");
    let (st, r) = ctx
        .call("PUT", &format!("/api/status-pages/{other}"), Some(b))
        .await;
    assert_eq!((st, &r["theme"]), (StatusCode::OK, &json!("auto")), "{r}");

    page["icon"] = json!("data:image/jpeg;base64,AAAA");
    let (st, err) = ctx
        .call("PUT", &format!("/api/status-pages/{slug}"), Some(page))
        .await;
    assert_eq!(
        (st, err["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("Only allowed PNG logo."))
    );

    let base = format!("/api/status-pages/{slug}/incidents");
    let (st, err) = ctx
        .call("POST", &base, Some(json!({"title": "t", "content": " "})))
        .await;
    assert_eq!(
        (st, err["error"].as_str()),
        (StatusCode::BAD_REQUEST, Some("Please input content"))
    );
    let (st, inc) = ctx
        .call(
            "POST",
            &base,
            Some(json!({"title": "t", "content": "c", "style": "weird"})),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{inc}");
    assert_eq!(
        (inc["style"].as_str(), inc["pin"].as_bool()),
        (Some("warning"), Some(true))
    );
    let iid = inc["id"].as_i64().expect("id");
    ctx.call("POST", &format!("/api/incidents/{iid}/resolve"), None)
        .await;
    let (_, list) = ctx.call("GET", &base, None).await;
    assert_eq!(
        (list[0]["resolved"].as_bool(), list[0]["pin"].as_bool()),
        (Some(true), Some(false))
    );

    ruptime_state::set_setting(
        &ctx.state.db,
        "entryPage",
        &json!(format!("statusPage-{slug}")),
    )
    .await
    .expect("setting");
    assert_eq!(
        ctx.call("DELETE", &format!("/api/status-pages/{slug}"), None)
            .await
            .0,
        StatusCode::NO_CONTENT
    );
    let entry = ruptime_state::get_setting(&ctx.state.db, "entryPage")
        .await
        .expect("setting");
    assert_eq!(entry, Some(json!("dashboard")));
    assert_eq!(
        ctx.call("GET", &format!("/api/status-pages/{slug}"), None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );
    ctx.call("DELETE", &format!("/api/status-pages/{other}"), None)
        .await;
}

#[tokio::test]
async fn backup_roundtrip_skip_and_overwrite() {
    let _g = LOCK.lock().await;
    let mut ctx = setup().await;
    let (_, tag) = ctx
        .call(
            "POST",
            "/api/tags",
            Some(json!({"name": unique("bt"), "color": "red"})),
        )
        .await;
    let (_, notif) = ctx
        .call(
            "POST",
            "/api/notifications",
            Some(json!({"name": unique("bn"), "provider": "echo"})),
        )
        .await;
    let (_, group) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": unique("bg"), "type": "group"})),
        )
        .await;
    let (_, m) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": unique("bm"), "parent_id": group["id"], "notification_ids": [notif["id"]],
                "tags": [{"tag_id": tag["id"], "value": "x"}]})),
        )
        .await;
    let slug = unique("bsp");
    ctx.call(
        "POST",
        "/api/status-pages",
        Some(json!({"slug": slug, "title": "B"})),
    )
    .await;
    let (_, mut sp) = ctx
        .call("GET", &format!("/api/status-pages/{slug}"), None)
        .await;
    sp["groups"] = json!([{"name": "g", "monitors": [{"monitor_id": m["id"]}]}]);
    ctx.call("PUT", &format!("/api/status-pages/{slug}"), Some(sp))
        .await;

    let (st, backup) = ctx
        .call("POST", "/api/backup/export", Some(json!({})))
        .await;
    assert_eq!(st, StatusCode::OK);
    // Count only this test's monitors: other test binaries share the database.
    let named = |list: &Value, name: &Value| {
        list.as_array()
            .map_or(0, |l| l.iter().filter(|x| &x["name"] == name).count())
    };

    // Skip mode: everything already exists, nothing is duplicated.
    let (st, err) = ctx
        .call(
            "POST",
            "/api/backup/import",
            Some(json!({"data": backup, "mode": "skip"})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{err}");
    let (_, list) = ctx.call("GET", "/api/monitors", None).await;
    assert_eq!(
        (named(&list, &m["name"]), named(&list, &group["name"])),
        (1, 1),
        "skip mode duplicated"
    );
    // Two same-named monitors of one backup are both imported: skip only matches pre-import rows.
    let dup_name = unique("bdup");
    let src = backup["monitors"]
        .as_array()
        .and_then(|l| l.iter().find(|x| x["name"] == m["name"]))
        .cloned()
        .expect("exported monitor");
    let mut dup = backup.clone();
    dup["monitors"] = json!(
        [990_001, 990_002]
            .iter()
            .map(|id| {
                let mut c = src.clone();
                c["id"] = json!(id);
                c["name"] = json!(dup_name);
                c["parent_id"] = Value::Null;
                c
            })
            .collect::<Vec<_>>()
    );
    let (st, err) = ctx
        .call(
            "POST",
            "/api/backup/import",
            Some(json!({"data": dup, "mode": "skip"})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{err}");
    let (_, list) = ctx.call("GET", "/api/monitors", None).await;
    assert_eq!(named(&list, &json!(dup_name)), 2);
    assert_eq!(
        ctx.call(
            "POST",
            "/api/backup/import",
            Some(json!({"data": {}, "mode": "merge"}))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (st, err) = ctx
        .call(
            "POST",
            "/api/backup/import",
            Some(json!({"data": {}, "mode": "overwrite"})),
        )
        .await;
    assert_eq!(
        st,
        StatusCode::BAD_REQUEST,
        "incomplete backup is rejected before deleting: {err}"
    );
    let (st, _) = ctx
        .call("GET", &format!("/api/monitors/{}", m["id"]), None)
        .await;
    assert_eq!(st, StatusCode::OK, "rejected import deleted nothing");

    // Overwrite: new ids, references remapped.
    ctx.commands();
    let (st, err) = ctx
        .call(
            "POST",
            "/api/backup/import",
            Some(json!({"data": backup, "mode": "overwrite"})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{err}");
    let cmds = ctx.commands();
    assert!(cmds.contains(&EngineCmd::Stop(m["id"].as_i64().expect("id"))));
    assert!(cmds.contains(&EngineCmd::MaintenanceChanged));
    let (_, list) = ctx.call("GET", "/api/monitors", None).await;
    assert_eq!(
        (named(&list, &m["name"]), named(&list, &group["name"])),
        (1, 1)
    );
    let list = list.as_array().expect("list");
    let new_m = list
        .iter()
        .find(|x| x["name"] == m["name"])
        .expect("imported monitor");
    let new_g = list
        .iter()
        .find(|x| x["name"] == group["name"])
        .expect("imported group");
    assert_ne!(new_m["id"], m["id"]);
    assert_eq!(new_m["parent_id"], new_g["id"]);
    assert_eq!(new_m["tags"][0]["value"], "x");
    assert_eq!(new_m["notification_ids"].as_array().map(Vec::len), Some(1));
    let (_, sp) = ctx
        .call("GET", &format!("/api/status-pages/{slug}"), None)
        .await;
    assert_eq!(sp["groups"][0]["monitors"][0]["monitor_id"], new_m["id"]);
}

#[tokio::test]
async fn server_info_and_catalogues() {
    let _g = LOCK.lock().await;
    let ctx = setup().await;
    let (_, info) = ctx.call("GET", "/api/server-info", None).await;
    assert_eq!(info["version"], env!("CARGO_PKG_VERSION"));
    assert!(
        !info["server_timezone"]
            .as_str()
            .unwrap_or_default()
            .is_empty()
    );
    let (_, types) = ctx.call("GET", "/api/monitor-types", None).await;
    assert_eq!(types.as_array().map(Vec::len), Some(5));
    let (_, providers) = ctx.call("GET", "/api/notification-providers", None).await;
    assert_eq!(providers[0]["id"], "echo");
    let (_, size) = ctx.call("GET", "/api/database/size", None).await;
    assert!(size["bytes"].as_i64().unwrap_or_default() > 0);
    assert_eq!(
        ctx.call("POST", "/api/database/shrink", None).await.0,
        StatusCode::NO_CONTENT
    );
}

#[tokio::test]
async fn malformed_bodies_are_400_api_errors() {
    let _g = LOCK.lock().await;
    let ctx = setup().await;
    for body in [
        json!({"name": "x", "interval": "x"}),
        json!({"name": "x", "accepted_statuscodes": [200]}),
    ] {
        let (st, err) = ctx.call("POST", "/api/monitors", Some(body)).await;
        assert_eq!(st, StatusCode::BAD_REQUEST);
        assert!(
            err["error"].as_str().is_some_and(|e| !e.is_empty()),
            "{err}"
        );
    }
}

#[tokio::test]
async fn websocket_forwards_live_events() {
    use futures::StreamExt;
    let _g = LOCK.lock().await;
    let ctx = setup().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("ws://{}/api/ws", listener.local_addr().expect("addr"));
    let app = ctx.app.clone();
    tokio::spawn(async move { axum::serve(listener, app).await });

    let (mut ws, _) = tokio_tungstenite::connect_async(url.as_str())
        .await
        .expect("ws connect");
    // The subscription starts in the upgrade task; resend within an overall deadline until the frame arrives.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let frame = loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no live event frame within 10 s"
        );
        ctx.state
            .events
            .send(LiveEvent::MonitorDeleted { id: 42 })
            .ok();
        match tokio::time::timeout(std::time::Duration::from_millis(200), ws.next()).await {
            Ok(Some(msg)) => break msg.expect("frame"),
            Ok(None) => panic!("websocket closed"),
            Err(_) => {}
        }
    };
    let v: Value = serde_json::from_str(frame.to_text().expect("text")).expect("json");
    assert_eq!(v, json!({"event": "monitor_deleted", "data": {"id": 42}}));
}

/// Auth extractor whose verdict a test can flip, to check that open sockets re-validate their session.
static SESSION_OK: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

struct FlagAuth;

impl crate::Auth for FlagAuth {}

impl FromRequestParts<AppState> for FlagAuth {
    type Rejection = StatusCode;
    async fn from_request_parts(_: &mut Parts, _: &AppState) -> Result<Self, StatusCode> {
        if SESSION_OK.load(std::sync::atomic::Ordering::SeqCst) {
            Ok(FlagAuth)
        } else {
            Err(StatusCode::UNAUTHORIZED)
        }
    }
}

#[tokio::test]
async fn websocket_closes_when_session_is_revoked_and_never_forwards_logged_out() {
    use futures::StreamExt;
    let _g = LOCK.lock().await;
    let ctx = setup().await;
    SESSION_OK.store(true, std::sync::atomic::Ordering::SeqCst);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let url = format!("ws://{}/api/ws", listener.local_addr().expect("addr"));
    let app = crate::routes::<FlagAuth>().with_state(ctx.state.clone());
    tokio::spawn(async move { axum::serve(listener, app).await });
    let (mut ws, _) = tokio_tungstenite::connect_async(url.as_str())
        .await
        .expect("ws connect");

    // Session still valid: LoggedOut is swallowed, the socket stays open and keeps forwarding.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "no frame within 10 s"
        );
        ctx.state.events.send(LiveEvent::LoggedOut).ok();
        ctx.state.events.send(LiveEvent::MaintenanceChanged).ok();
        match tokio::time::timeout(std::time::Duration::from_millis(200), ws.next()).await {
            Ok(Some(msg)) => {
                let v: Value = serde_json::from_str(msg.expect("frame").to_text().expect("text"))
                    .expect("json");
                assert_eq!(v["event"], "maintenance_changed");
                break;
            }
            Ok(None) => panic!("closed while the session was valid"),
            Err(_) => {}
        }
    }

    SESSION_OK.store(false, std::sync::atomic::Ordering::SeqCst);
    ctx.state.events.send(LiveEvent::LoggedOut).ok();
    let closed = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while let Some(msg) = ws.next().await {
            match msg {
                Ok(m) if m.is_close() => return true,
                Ok(m) => {
                    let v: Value =
                        serde_json::from_str(m.to_text().unwrap_or_default()).unwrap_or_default();
                    assert_ne!(v["event"], "logged_out", "LoggedOut must not be forwarded");
                }
                Err(_) => return true,
            }
        }
        true
    })
    .await;
    SESSION_OK.store(true, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(
        closed.ok(),
        Some(true),
        "socket closes once the session is gone"
    );
}

#[tokio::test]
async fn revision2_routes_and_group_cascade() {
    let _g = LOCK.lock().await;
    let mut ctx = setup().await;

    // Path / query extraction errors are ApiError JSON too.
    let (st, err) = ctx.call("GET", "/api/monitors/abc", None).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(
        err["error"].as_str().is_some_and(|e| !e.is_empty()),
        "{err}"
    );
    let (st, err) = ctx
        .call("GET", "/api/important-heartbeats?page=x", None)
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert!(err["error"].is_string(), "{err}");

    // path_name and group pause/resume cascade.
    let (_, g) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": unique("pg"), "type": "group"})),
        )
        .await;
    let gid = g["id"].as_i64().expect("id");
    let (_, c) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": unique("pc"), "parent_id": gid})),
        )
        .await;
    let cid = c["id"].as_i64().expect("id");
    assert_eq!(
        c["path_name"],
        format!(
            "{} / {}",
            g["name"].as_str().unwrap_or_default(),
            c["name"].as_str().unwrap_or_default()
        )
    );
    // Revision 3: pause/resume of a group changes only the group; the engine handles the subtree.
    ctx.commands();
    ctx.call("POST", &format!("/api/monitors/{cid}/pause"), None)
        .await;
    assert_eq!(ctx.commands(), vec![EngineCmd::Stop(cid)]);
    ctx.call("POST", &format!("/api/monitors/{gid}/pause"), None)
        .await;
    assert_eq!(ctx.commands(), vec![EngineCmd::Stop(gid)]);
    let (_, c2) = ctx.call("GET", &format!("/api/monitors/{cid}"), None).await;
    assert_eq!(c2["active"], false);

    // An edit never re-activates a paused monitor.
    let mut edit = c2.clone();
    edit["active"] = json!(true);
    let (_, c3) = ctx
        .call("PUT", &format!("/api/monitors/{cid}"), Some(edit))
        .await;
    assert_eq!(c3["active"], false);
    assert_eq!(ctx.commands(), vec![EngineCmd::Stop(cid)]);

    ctx.call("POST", &format!("/api/monitors/{gid}/resume"), None)
        .await;
    assert_eq!(ctx.commands(), vec![EngineCmd::Restart(gid)]);
    let (_, g2) = ctx.call("GET", &format!("/api/monitors/{gid}"), None).await;
    let (_, c4) = ctx.call("GET", &format!("/api/monitors/{cid}"), None).await;
    assert_eq!(
        (g2["active"].as_bool(), c4["active"].as_bool()),
        (Some(true), Some(false)),
        "child stays paused"
    );
    assert_eq!(
        ctx.call("POST", "/api/monitors/999999999/pause", None)
            .await
            .0,
        StatusCode::NOT_FOUND
    );

    // Important heartbeats across all monitors, newest first. Far-future beats from an earlier run
    // would sort ahead of these, so clear them first.
    sqlx::query("DELETE FROM heartbeats WHERE time > now() + interval '900 days'")
        .execute(&ctx.state.db)
        .await
        .expect("clear future beats");
    for (id, mins) in [(gid, 2), (cid, 1)] {
        sqlx::query("INSERT INTO heartbeats (monitor_id, status, time, important) VALUES ($1, 1, now() + make_interval(days => 1000, mins => $2), TRUE)")
            .bind(id)
            .bind(mins)
            .execute(&ctx.state.db)
            .await
            .expect("beat");
    }
    let (_, page) = ctx
        .call("GET", "/api/important-heartbeats?per_page=2", None)
        .await;
    assert_eq!(page["items"][0]["monitor_id"], gid);
    assert_eq!(page["items"][1]["monitor_id"], cid);
    assert!(page["total"].as_i64().unwrap_or_default() >= 2);

    // VAPID key: generated once, then stable.
    let (st, k1) = ctx.call("GET", "/api/webpush/vapid-public-key", None).await;
    assert_eq!(st, StatusCode::OK);
    let (_, k2) = ctx.call("GET", "/api/webpush/vapid-public-key", None).await;
    assert!(k1["key"].as_str().is_some_and(|k| !k.is_empty()));
    assert_eq!(k1, k2);

    let (_, info) = ctx.call("GET", "/api/server-info", None).await;
    assert!(info["is_container"].is_boolean());
}

#[tokio::test]
async fn backup_rejects_parent_cycles_and_repairs_entry_page() {
    let _g = LOCK.lock().await;
    let ctx = setup().await;
    // A monitor of our own: a rejected overwrite must leave it in place (other test binaries share the DB,
    // so the global monitor count is not stable).
    let (_, keep) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": unique("keep")})),
        )
        .await;
    let keep_id = keep["id"].as_i64().expect("id");
    let (_, mut backup) = ctx
        .call("POST", "/api/backup/export", Some(json!({})))
        .await;
    backup["monitors"] =
        json!([{"id": 900001, "name": unique("self"), "type": "group", "parent_id": 900001}]);
    let (st, err) = ctx
        .call(
            "POST",
            "/api/backup/import",
            Some(json!({"data": backup, "mode": "overwrite"})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST, "{err}");
    let (st, kept) = ctx
        .call("GET", &format!("/api/monitors/{keep_id}"), None)
        .await;
    assert_eq!(
        (st, &kept["name"]),
        (StatusCode::OK, &keep["name"]),
        "nothing deleted"
    );

    ruptime_state::set_setting(&ctx.state.db, "entryPage", &json!("statusPage-gone-page"))
        .await
        .expect("setting");
    backup["monitors"] = json!([]);
    backup["status_pages"] = json!([]);
    let (st, err) = ctx
        .call(
            "POST",
            "/api/backup/import",
            Some(json!({"data": backup, "mode": "overwrite"})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT, "{err}");
    let entry = ruptime_state::get_setting(&ctx.state.db, "entryPage")
        .await
        .expect("setting");
    assert_eq!(entry, Some(json!("dashboard")));
}

#[tokio::test]
async fn check_domain_reports_unsupported_targets() {
    let _g = LOCK.lock().await;
    let ctx = setup().await;
    let (st, v) = ctx
        .call("POST", "/api/check-domain", Some(json!({"type": "push"})))
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(
        v,
        json!({"ok": false, "msg": "domain_expiry_unsupported_monitor_type", "msgi18n": true, "meta": {}})
    );
    let (_, v) = ctx
        .call(
            "POST",
            "/api/check-domain",
            Some(json!({"type": "http", "url": "https://example.local/x"})),
        )
        .await;
    assert_eq!(v["msg"], "domain_expiry_unsupported_is_icann");
    assert_eq!(
        v["meta"],
        json!({"domain": "example.local", "publicSuffix": "local"})
    );
}

#[tokio::test]
async fn domain_info_reads_the_cached_expiry() {
    let _g = LOCK.lock().await;
    let ctx = setup().await;
    let domain = format!("{}.com", unique("dom"));
    let (_, m) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": unique("dom"), "type": "http", "url": format!("https://www.{domain}/x")})),
        )
        .await;
    let id = m["id"].as_i64().expect("id");
    let path = format!("/api/monitors/{id}/domain-info");
    let (st, v) = ctx.call("GET", &path, None).await;
    assert_eq!((st, v), (StatusCode::OK, Value::Null));
    sqlx::query(
        "INSERT INTO domain_expiry (domain, expiry, last_check) VALUES ($1, now() + interval '40 days 1 hour', now())",
    )
    .bind(&domain)
    .execute(&ctx.state.db)
    .await
    .expect("domain_expiry");
    let (_, v) = ctx.call("GET", &path, None).await;
    assert_eq!(v["daysRemaining"], 40, "{v}");
    assert!(v["expiresOn"].is_string(), "{v}");
    let (st, _) = ctx.call("GET", "/api/monitors/0/domain-info", None).await;
    assert_eq!(st, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn revision3_status_pages_incidents_and_proxies() {
    let _g = LOCK.lock().await;
    let ctx = setup().await;
    let slug = unique("r3");
    let (_, sp) = ctx
        .call(
            "POST",
            "/api/status-pages",
            Some(json!({"slug": slug, "title": "R3"})),
        )
        .await;
    let mut ids = vec![];
    for _ in 0..2 {
        let (_, m) = ctx
            .call(
                "POST",
                "/api/monitors",
                Some(json!({"name": unique("r3m")})),
            )
            .await;
        ids.push(m["id"].clone());
    }
    let mut page = sp.clone();
    page["analytics_type"] = json!("umami");
    page["analytics_id"] = json!("site-1");
    page["analytics_script_url"] = json!("https://stats.example.com/script.js");
    page["rss_title"] = json!("Feed");
    page["show_only_last_heartbeat"] = json!(true);
    page["groups"] = json!([
        {"name": "A", "monitors": [{"monitor_id": ids[0], "send_url": true, "custom_url": "https://a.example"}, {"monitor_id": ids[1]}]},
        {"name": "B"}
    ]);
    let (st, saved) = ctx
        .call(
            "PUT",
            &format!("/api/status-pages/{slug}"),
            Some(page.clone()),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{saved}");
    assert_eq!(saved["analytics_type"], "umami");
    assert_eq!(saved["analytics_id"], "site-1");
    assert_eq!(
        saved["analytics_script_url"],
        "https://stats.example.com/script.js"
    );
    assert_eq!(saved["rss_title"], "Feed");
    assert_eq!(saved["show_only_last_heartbeat"], true);
    assert_eq!(
        saved["groups"][0]["monitors"][0]["custom_url"],
        "https://a.example"
    );

    // Reordering groups and monitors persists.
    let g = saved["groups"].clone();
    let mut a = g[0].clone();
    a["monitors"] = json!([g[0]["monitors"][1], g[0]["monitors"][0]]);
    page["groups"] = json!([g[1], a]);
    page["analytics_type"] = json!("");
    let (_, re) = ctx
        .call(
            "PUT",
            &format!("/api/status-pages/{slug}"),
            Some(page.clone()),
        )
        .await;
    assert_eq!(re["groups"][0]["name"], "B");
    assert_eq!(re["groups"][1]["monitors"][0]["monitor_id"], ids[1]);
    assert_eq!(
        re["groups"][1]["monitors"][1]["custom_url"],
        "https://a.example"
    );
    assert_eq!(
        re["analytics_type"],
        Value::Null,
        "empty type is stored as NULL"
    );

    for (k, v, msg) in [
        ("analytics_type", json!("tracker"), "Invalid analytics type"),
        (
            "analytics_script_url",
            json!("javascript:alert(1)"),
            "Invalid analytics script URL",
        ),
    ] {
        let mut bad = page.clone();
        bad[k] = v;
        let (st, err) = ctx
            .call("PUT", &format!("/api/status-pages/{slug}"), Some(bad))
            .await;
        assert_eq!(
            (st, err["error"].as_str()),
            (StatusCode::BAD_REQUEST, Some(msg))
        );
    }

    // Incidents: a missing pin means pinned, an explicit false is kept; unpin-all clears the page.
    let base = format!("/api/status-pages/{slug}/incidents");
    let (_, i1) = ctx
        .call("POST", &base, Some(json!({"title": "t", "content": "c"})))
        .await;
    assert_eq!(i1["pin"], true);
    let (_, i2) = ctx
        .call(
            "POST",
            &base,
            Some(json!({"title": "t", "content": "c", "pin": false})),
        )
        .await;
    assert_eq!(i2["pin"], false);
    let (_, e) = ctx
        .call(
            "PUT",
            &format!("/api/incidents/{}", i2["id"]),
            Some(json!({"title": "t2", "content": "c"})),
        )
        .await;
    assert_eq!(e["pin"], true, "edit without pin pins");
    assert_eq!(
        ctx.call("POST", &format!("{base}/unpin"), None).await.0,
        StatusCode::NO_CONTENT
    );
    let (_, list) = ctx.call("GET", &base, None).await;
    assert!(
        list.as_array()
            .expect("list")
            .iter()
            .all(|i| i["pin"] == false),
        "{list}"
    );
    assert_eq!(
        ctx.call(
            "POST",
            "/api/status-pages/no-such-page/incidents/unpin",
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    // Proxies store `active`; the backup export carries it and the status page fields.
    let (_, p) = ctx
        .call(
            "POST",
            "/api/proxies",
            Some(json!({"protocol": "http", "host": "r3", "port": 3128, "active": false})),
        )
        .await;
    assert_eq!(p["active"], false);
    let (_, all) = ctx.call("GET", "/api/proxies", None).await;
    assert!(
        all.as_array()
            .expect("list")
            .iter()
            .any(|x| x["id"] == p["id"] && x["active"] == false)
    );
    let (_, backup) = ctx
        .call("POST", "/api/backup/export", Some(json!({})))
        .await;
    assert!(
        backup["proxies"]
            .as_array()
            .expect("proxies")
            .iter()
            .any(|x| x["id"] == p["id"] && x["active"] == false)
    );
    let exported = backup["status_pages"]
        .as_array()
        .expect("pages")
        .iter()
        .find(|x| x["slug"] == slug.as_str())
        .cloned()
        .expect("page");
    assert_eq!(exported["rss_title"], "Feed");
    assert_eq!(
        exported["groups"][1]["monitors"][1]["custom_url"],
        "https://a.example"
    );
    ctx.call("DELETE", &format!("/api/proxies/{}", p["id"]), None)
        .await;
    ctx.call("DELETE", &format!("/api/status-pages/{slug}"), None)
        .await;
}

#[tokio::test]
async fn revision3_monitor_routes() {
    let _g = LOCK.lock().await;
    let mut ctx = setup().await;

    // Save-time validation: common upstream checks and the monitors-svc ones.
    for (body, msg) in [
        (
            json!({"type": "http", "config": {"responseMaxLength": -1}}),
            "Response max length cannot be less than 0",
        ),
        (
            json!({"type": "http", "config": {"responseMaxLength": 2_000_000}}),
            "Response max length cannot be more than 1048576 bytes",
        ),
        (
            json!({"type": "http", "config": {"headers": "{nope"}}),
            "Headers must be valid JSON",
        ),
        (
            json!({"type": "ping", "config": {"packetSize": 70000}}),
            "Packet size must be between 1 and 65500",
        ),
        (
            json!({"type": "ping", "config": {"ping_count": 101}}),
            "Echo requests count must be between 1 and 100",
        ),
        (
            json!({"type": "ping", "timeout": 500}),
            "Timeout must be between 1 and 300 seconds",
        ),
        (
            json!({"type": "pm2", "config": {"systemServiceName": " "}}),
            "PM2 process name is required.",
        ),
    ] {
        let mut body = body;
        body["name"] = json!(unique("v"));
        let (st, err) = ctx.call("POST", "/api/monitors", Some(body.clone())).await;
        assert_eq!(st, StatusCode::BAD_REQUEST, "{body}");
        assert!(
            err["error"].as_str().is_some_and(|e| e.starts_with(msg)),
            "{err} vs {msg}"
        );
    }
    let (st, ping) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": unique("p"), "type": "ping", "timeout": 9.6})),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{ping}");
    assert_eq!(ping["timeout"], 10.0, "ping timeout is rounded");

    // Heartbeats: ?hours=N is the window oldest first; per-monitor reads carry `response`, bulk ones not.
    let (_, m) = ctx
        .call(
            "POST",
            "/api/monitors",
            Some(json!({"name": unique("hb"), "type": "push", "interval": 45})),
        )
        .await;
    let id = m["id"].as_i64().expect("id");
    for (mins, important) in [(300, true), (90, true), (30, false)] {
        sqlx::query("INSERT INTO heartbeats (monitor_id, status, time, important, response) VALUES ($1, 1, now() - make_interval(mins => $2), $3, 'body')")
            .bind(id)
            .bind(mins)
            .bind(important)
            .execute(&ctx.state.db)
            .await
            .expect("beat");
    }
    let (_, beats) = ctx
        .call(
            "GET",
            &format!("/api/monitors/{id}/heartbeats?hours=2"),
            None,
        )
        .await;
    let beats = beats.as_array().expect("list").clone();
    assert_eq!(beats.len(), 2);
    assert!(
        beats[0]["time"].as_str() < beats[1]["time"].as_str(),
        "oldest first"
    );
    assert_eq!(beats[0]["response"], "body");
    let (_, imp) = ctx
        .call(
            "GET",
            &format!("/api/monitors/{id}/important-heartbeats"),
            None,
        )
        .await;
    assert_eq!(imp["items"][0]["response"], "body");
    let (_, latest) = ctx.call("GET", "/api/heartbeats/latest", None).await;
    assert!(latest[id.to_string()][0].get("response").is_none());
    let (_, all) = ctx.call("GET", "/api/important-heartbeats", None).await;
    assert!(
        all["items"]
            .as_array()
            .expect("items")
            .iter()
            .all(|b| b.get("response").is_none())
    );
    assert_eq!(
        ctx.call(
            "GET",
            &format!("/api/monitors/{id}/heartbeats?hours=0"),
            None
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );

    // Push examples: list, placeholder replaced by the push URL, first "60" by the interval.
    let (_, list) = ctx.call("GET", "/api/push-examples", None).await;
    assert_eq!(list.as_array().map(Vec::len), Some(10));
    assert!(
        list.as_array()
            .expect("list")
            .contains(&json!({"id": "bash-curl", "name": "Bash (curl)"}))
    );
    ruptime_state::set_setting(
        &ctx.state.db,
        "primaryBaseURL",
        &json!("https://up.example/"),
    )
    .await
    .expect("setting");
    let (st, ex) = ctx
        .call(
            "GET",
            &format!("/api/monitors/{id}/push-example?language=bash-curl"),
            None,
        )
        .await;
    ruptime_state::set_setting(&ctx.state.db, "primaryBaseURL", &json!(""))
        .await
        .expect("setting");
    assert_eq!(st, StatusCode::OK, "{ex}");
    let code = ex["code"].as_str().expect("code");
    let token = m["push_token"].as_str().expect("token");
    assert!(
        code.contains(&format!(
            "PUSH_URL=\"https://up.example/api/push/{token}?status=up&msg=OK&ping=\""
        )),
        "{code}"
    );
    assert!(code.contains("INTERVAL=45"), "{code}");
    assert_eq!(
        ctx.call(
            "GET",
            &format!("/api/monitors/{id}/push-example?language=Bad_1"),
            None
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    assert_eq!(
        ctx.call(
            "GET",
            &format!("/api/monitors/{id}/push-example?language=cobol"),
            None
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );

    // Screenshot: 404 until the file exists, then served as PNG without caching.
    let dir = std::env::temp_dir().join(format!("ruptime-api-{}", crate::gen_secret(8)));
    std::fs::create_dir_all(dir.join("screenshots")).expect("dir");
    let mut config = (*ctx.state.config).clone();
    config.data_dir = dir.to_string_lossy().into_owned();
    let mut state = ctx.state.clone();
    state.config = Arc::new(config);
    let app = crate::routes::<NoAuth>().with_state(state);
    let uri = format!("/api/monitors/{id}/screenshot");
    assert_eq!(call(&app, "GET", &uri, None).await.0, StatusCode::NOT_FOUND);
    std::fs::write(
        dir.join("screenshots").join(format!("{id}.png")),
        b"\x89PNG",
    )
    .expect("write");
    let res = app
        .clone()
        .oneshot(
            Request::builder()
                .uri(&uri)
                .body(Body::empty())
                .expect("req"),
        )
        .await
        .expect("res");
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers()["content-type"], "image/png");
    assert_eq!(res.headers()["cache-control"], "no-store");
    for (name, value) in [
        ("sec-fetch-dest", "image"),
        ("accept", "image/avif,image/webp,*/*;q=0.8"),
    ] {
        let img = Request::builder()
            .uri(&uri)
            .header(name, value)
            .body(Body::empty())
            .expect("req");
        let res = app.clone().oneshot(img).await.expect("res");
        assert_eq!(res.status(), StatusCode::BAD_REQUEST);
    }
    let _ = std::fs::remove_dir_all(&dir);

    // Tags: assign to exactly these monitors; existing values stay.
    let (_, tag) = ctx
        .call(
            "POST",
            "/api/tags",
            Some(json!({"name": unique("t"), "color": "#fff"})),
        )
        .await;
    let tid = tag["id"].as_i64().expect("tag");
    let mut tagged = m.clone();
    tagged["tags"] = json!([{"tag_id": tid, "value": "keep"}]);
    ctx.call("PUT", &format!("/api/monitors/{id}"), Some(tagged))
        .await;
    let pid = ping["id"].as_i64().expect("id");
    ctx.events();
    let (st, _) = ctx
        .call(
            "PUT",
            &format!("/api/tags/{tid}/monitors"),
            Some(json!({"monitor_ids": [id, pid], "value": "new"})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let changed: Vec<i64> = ctx
        .events()
        .into_iter()
        .filter_map(|e| match e {
            LiveEvent::MonitorChanged(m) => Some(m.id),
            _ => None,
        })
        .collect();
    assert_eq!(changed, vec![pid], "only the newly tagged monitor changed");
    let values = |mid: i64| {
        let db = ctx.state.db.clone();
        async move {
            sqlx::query_scalar::<_, String>(
                "SELECT value FROM monitor_tags WHERE tag_id = $1 AND monitor_id = $2",
            )
            .bind(tid)
            .bind(mid)
            .fetch_all(&db)
            .await
            .expect("values")
        }
    };
    assert_eq!(values(id).await, ["keep"]);
    assert_eq!(values(pid).await, ["new"]);
    ctx.call(
        "PUT",
        &format!("/api/tags/{tid}/monitors"),
        Some(json!({"monitor_ids": [pid]})),
    )
    .await;
    assert!(values(id).await.is_empty());
    // Additive: tags `id` again and leaves `pid` (not in the list) tagged.
    ctx.call(
        "PUT",
        &format!("/api/tags/{tid}/monitors"),
        Some(json!({"monitor_ids": [id], "add": true})),
    )
    .await;
    assert_eq!(values(id).await, [""]);
    assert_eq!(values(pid).await, ["new"]);
    assert_eq!(
        ctx.call(
            "PUT",
            "/api/tags/999999999/monitors",
            Some(json!({"monitor_ids": []}))
        )
        .await
        .0,
        StatusCode::NOT_FOUND
    );
    ctx.call("DELETE", &format!("/api/tags/{tid}"), None).await;
}

#[tokio::test]
async fn revision3_timezone_init_and_maintenance_fields() {
    let _g = LOCK.lock().await;
    let ctx = setup().await;
    let db = &ctx.state.db;
    sqlx::query("DELETE FROM settings WHERE key IN ('initServerTimezone', 'serverTimezone')")
        .execute(db)
        .await
        .expect("reset");
    assert_eq!(
        ctx.call(
            "POST",
            "/api/server-timezone/init",
            Some(json!({"timezone": "Mars/Base"}))
        )
        .await
        .0,
        StatusCode::BAD_REQUEST
    );
    let (st, _) = ctx
        .call(
            "POST",
            "/api/server-timezone/init",
            Some(json!({"timezone": "Europe/Vienna"})),
        )
        .await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    ctx.call(
        "POST",
        "/api/server-timezone/init",
        Some(json!({"timezone": "Asia/Tokyo"})),
    )
    .await;
    let get =
        |k: &'static str| async move { ruptime_state::get_setting(db, k).await.expect("get") };
    assert_eq!(
        get("serverTimezone").await,
        Some(json!("Europe/Vienna")),
        "only the first call counts"
    );
    assert_eq!(get("initServerTimezone").await, Some(json!(true)));
    // An explicitly set zone is never replaced.
    sqlx::query("DELETE FROM settings WHERE key = 'initServerTimezone'")
        .execute(db)
        .await
        .expect("reset");
    ruptime_state::set_setting(db, "serverTimezone", &json!("UTC"))
        .await
        .expect("set");
    ctx.call(
        "POST",
        "/api/server-timezone/init",
        Some(json!({"timezone": "Asia/Tokyo"})),
    )
    .await;
    assert_eq!(get("serverTimezone").await, Some(json!("UTC")));

    // Maintenance reads fill the computed fields; writes ignore them.
    let (st, mt) = ctx
        .call(
            "POST",
            "/api/maintenance",
            Some(json!({"title": unique("mt"), "strategy": "recurring-interval", "active": true, "interval_day": 1,
                "start_time": "00:00", "end_time": "23:59", "timezone": "UTC",
                "created_at": "2001-01-01T00:00:00Z", "status": "ended", "duration_minutes": 5})),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{mt}");
    assert!(
        mt["created_at"]
            .as_str()
            .is_some_and(|c| !c.starts_with("2001")),
        "{mt}"
    );
    assert_eq!(mt["duration_minutes"], 1439);
    assert_eq!(mt["timezone_offset"], "+00:00");
    assert!(
        !mt["timeslots"].as_array().expect("slots").is_empty(),
        "{mt}"
    );
    ctx.call("DELETE", &format!("/api/maintenance/{}", mt["id"]), None)
        .await;
}

#[test]
fn websocket_origin_check() {
    use axum::http::HeaderMap;
    let h = |pairs: &[(&'static str, &'static str)]| {
        let mut m = HeaderMap::new();
        for (k, v) in pairs {
            m.insert(*k, v.parse().expect("value"));
        }
        m
    };
    let ok = crate::system::origin_allowed;
    assert!(ok(&h(&[("host", "up.example:3001")]), false), "no origin");
    assert!(ok(
        &h(&[
            ("host", "up.example:3001"),
            ("origin", "http://up.example:3001")
        ]),
        false
    ));
    assert!(ok(
        &h(&[("host", "UP.example"), ("origin", "https://up.example/")]),
        false
    ));
    assert!(!ok(
        &h(&[("host", "up.example"), ("origin", "https://evil.example")]),
        false
    ));
    assert!(
        !ok(&h(&[("host", "up.example"), ("origin", "null")]), false),
        "invalid origin"
    );
    let proxied = h(&[
        ("host", "internal:3001"),
        ("origin", "https://up.example"),
        ("x-forwarded-host", "up.example"),
    ]);
    assert!(!ok(&proxied, false));
    assert!(ok(&proxied, true));
}

async fn call_with(
    app: &Router,
    method: &str,
    uri: &str,
    headers: &[(&str, &str)],
    body: Option<Value>,
) -> (StatusCode, axum::http::HeaderMap, Vec<u8>) {
    let mut req = Request::builder()
        .method(method)
        .uri(uri)
        .header("content-type", "application/json");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    let req = req
        .body(Body::from(body.map(|b| b.to_string()).unwrap_or_default()))
        .expect("request");
    let res = app.clone().oneshot(req).await.expect("response");
    let (parts, body) = res.into_parts();
    let bytes = axum::body::to_bytes(body, usize::MAX).await.expect("body");
    (parts.status, parts.headers, bytes.to_vec())
}

fn json_of(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap_or(Value::Null)
}

#[tokio::test]
async fn public_api_and_mcp_with_api_key() {
    let _g = LOCK.lock().await;
    let ctx = setup().await;
    let db = &ctx.state.db;
    let app = &ctx.app;
    let user: i64 = sqlx::query_scalar(
        "INSERT INTO users (username, password_hash) VALUES ($1, 'x') RETURNING id",
    )
    .bind(unique("apiuser"))
    .fetch_one(db)
    .await
    .expect("user");
    let key = ruptime_auth::test_hooks::create_api_key(db, user)
        .await
        .expect("key");
    let bearer = format!("Bearer {key}");
    let auth = [("authorization", bearer.as_str())];

    ruptime_state::set_setting(db, "apiEnabled", &json!(false))
        .await
        .expect("setting");
    let (st, _, b) = call_with(app, "GET", "/api/info", &auth, None).await;
    assert_eq!(st, StatusCode::FORBIDDEN);
    assert_eq!(
        json_of(&b),
        json!({"ok": false, "msg": "The API is disabled"})
    );

    ruptime_state::set_setting(db, "apiEnabled", &json!(true))
        .await
        .expect("setting");
    let (st, _, b) = call_with(app, "GET", "/api/info", &[], None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert_eq!(json_of(&b)["msg"], "Missing API key");
    let (st, _, b) = call_with(
        app,
        "GET",
        "/api/info",
        &[("authorization", "Bearer uk999999_nope")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);
    assert_eq!(json_of(&b)["msg"], "Invalid API key");
    let (st, _, b) = call_with(app, "GET", "/api/info", &auth, None).await;
    assert_eq!(st, StatusCode::OK);
    let info = json_of(&b);
    assert_eq!(info["ok"], true);
    assert_eq!(info["info"]["dbType"], "postgres");
    assert_eq!(info["info"]["version"], env!("CARGO_PKG_VERSION"));
    assert!(
        info["info"]["serverTimezoneOffset"]
            .as_str()
            .is_some_and(|o| o.len() == 6)
    );

    let group = unique("grp");
    let gid: i64 = sqlx::query_scalar(
        "INSERT INTO monitors (name, type, active, weight) VALUES ($1, 'group', FALSE, 5) RETURNING id",
    )
    .bind(&group)
    .fetch_one(db)
    .await
    .expect("group");
    let cid: i64 = sqlx::query_scalar(
        "INSERT INTO monitors (name, type, parent_id, url) VALUES ('child', 'http', $1, 'https://u:pw@child.example.com/p?k=1') RETURNING id",
    )
    .bind(gid)
    .fetch_one(db)
    .await
    .expect("child");
    let (st, _, b) = call_with(app, "GET", "/api/monitors", &auth, None).await;
    assert_eq!(st, StatusCode::OK);
    let list = json_of(&b);
    assert_eq!(list["ok"], true);
    let find = |id: i64| {
        list["monitors"]
            .as_array()
            .and_then(|a| a.iter().find(|m| m["id"] == id).cloned())
            .expect("monitor listed")
    };
    let child = find(cid);
    assert_eq!(child["path"], json!([group.clone(), "child"]));
    assert_eq!(child["pathName"], format!("{group} / child"));
    assert_eq!(
        child["active"], false,
        "a paused parent makes the child inactive"
    );
    assert_eq!(child["parent"], gid);
    assert_eq!(find(gid)["childrenIDs"], json!([cid]));
    assert!(child.get("url").is_none(), "compact form only");
    // Without an API key the dashboard payload (a plain array) is returned.
    let (st, _, b) = call_with(app, "GET", "/api/monitors", &[], None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(json_of(&b).is_array());

    // Status list for dashboards: last heartbeat and uptime per monitor.
    sqlx::query("INSERT INTO heartbeats (monitor_id, status, time, msg, ping) VALUES ($1, 0, now() - interval '2 min', 'old', 10), ($1, 1, now(), 'ok', 42)")
        .bind(cid)
        .execute(db)
        .await
        .expect("beats");
    let (st, _, b) = call_with(app, "GET", "/api/uptime", &auth, None).await;
    assert_eq!(st, StatusCode::OK);
    let up = json_of(&b);
    assert_eq!(up["ok"], true);
    let row = |id: i64| {
        up["uptime"]
            .as_array()
            .and_then(|a| a.iter().find(|m| m["id"] == id).cloned())
            .expect("monitor in uptime list")
    };
    let c = row(cid);
    assert_eq!(
        (c["status"].clone(), c["ping"].clone()),
        (json!(1), json!(42.0)),
        "newest beat wins"
    );
    assert_eq!(c["pathName"], format!("{group} / child"));
    assert_eq!(c["host"], "child.example.com", "host only, no credentials");
    assert!(c["uptime24h"].is_number() && c["lastCheck"].is_string());
    assert_eq!(row(gid)["status"], Value::Null, "no beats yet");
    let (st, _, _) = call_with(
        app,
        "GET",
        "/api/uptime",
        &[("authorization", "Bearer uk999999_nope")],
        None,
    )
    .await;
    assert_eq!(st, StatusCode::UNAUTHORIZED);

    let (st, _, b) = call_with(app, "GET", "/api/openapi.json", &auth, None).await;
    assert_eq!(st, StatusCode::OK);
    let doc = json_of(&b);
    assert_eq!(doc["openapi"], "3.1.0");
    assert_eq!(
        doc["paths"]["/api/monitors"]["get"]["operationId"],
        "get_monitors"
    );
    assert_eq!(
        doc["paths"]["/api/uptime"]["get"]["operationId"],
        "get_uptime_status"
    );
    let (st, h, b) = call_with(app, "GET", "/api/docs", &auth, None).await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        h["content-type"]
            .to_str()
            .is_ok_and(|c| c.starts_with("text/html"))
    );
    let html = String::from_utf8(b).expect("utf8");
    assert!(html.contains("\"get_info\"") && !html.contains("/*OPENAPI*/"));
    assert!(
        !html.contains("http://") && !html.contains("https://"),
        "no external assets"
    );

    let mcp = |body: Value| async move {
        let (st, h, b) = call_with(app, "POST", "/mcp", &auth, Some(body)).await;
        (st, h, json_of(&b))
    };
    // MCP has its own switch: on by default, independent of the REST API.
    ruptime_state::set_setting(db, "apiEnabled", &json!(false))
        .await
        .expect("setting");
    sqlx::query("DELETE FROM settings WHERE key = 'mcpEnabled'")
        .execute(db)
        .await
        .expect("reset");
    let ping = json!({"jsonrpc": "2.0", "id": 0, "method": "ping"});
    assert_eq!(mcp(ping.clone()).await.0, StatusCode::OK);
    ruptime_state::set_setting(db, "mcpEnabled", &json!(false))
        .await
        .expect("setting");
    let (st, _, r) = mcp(ping).await;
    assert_eq!(
        (st, r),
        (
            StatusCode::FORBIDDEN,
            json!({"ok": false, "msg": "MCP is disabled"})
        )
    );
    ruptime_state::set_setting(db, "mcpEnabled", &json!(true))
        .await
        .expect("setting");
    ruptime_state::set_setting(db, "apiEnabled", &json!(true))
        .await
        .expect("setting");
    let (st, h, r) = mcp(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "1"}}})).await;
    assert_eq!(st, StatusCode::OK);
    assert!(
        h["content-type"]
            .to_str()
            .is_ok_and(|c| c.starts_with("application/json"))
    );
    assert_eq!(r["id"], 1);
    assert_eq!(r["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(r["result"]["serverInfo"]["name"], "ruptime");
    assert!(r["result"]["capabilities"]["tools"].is_object());
    let (_, _, r) = mcp(json!({"jsonrpc": "2.0", "id": "a", "method": "initialize", "params": {"protocolVersion": "1999-01-01"}})).await;
    assert_eq!(r["result"]["protocolVersion"], "2025-11-25");
    let (st, _, r) = mcp(json!({"jsonrpc": "2.0", "method": "notifications/initialized"})).await;
    assert_eq!((st, r), (StatusCode::ACCEPTED, Value::Null));
    let (_, _, r) = mcp(json!({"jsonrpc": "2.0", "id": 2, "method": "tools/list"})).await;
    let names: Vec<&str> = r["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    assert_eq!(names[..2], ["get_info", "get_monitors"]);
    assert!(names.contains(&"update_monitor") && names.contains(&"list_monitor_types"));
    let (_, _, r) = mcp(json!({"jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": {"name": "get_monitors", "arguments": {}}})).await;
    let text = r["result"]["content"][0]["text"].as_str().expect("text");
    assert!(text.contains('\n'), "pretty JSON");
    assert!(json_of(text.as_bytes())["monitors"].is_array());
    let (_, _, r) = mcp(json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "get_monitors", "arguments": {"tag": "prod", "limit": "abc"}}})).await;
    assert_eq!(
        r["error"]["code"], -32602,
        "malformed filter is rejected, not dropped: {r}"
    );

    // Monitor tools: changes need mcpWriteEnabled; password fields are masked and survive an update.
    let tool = |name: &'static str, arguments: Value| async move {
        let (_, _, r) = mcp(json!({"jsonrpc": "2.0", "id": 30, "method": "tools/call",
            "params": {"name": name, "arguments": arguments}}))
        .await;
        let text = r["result"]["content"][0]["text"]
            .as_str()
            .expect("text")
            .to_owned();
        (r["result"]["isError"] == true, text)
    };
    let new = json!({"monitor": {"name": "mcp", "type": "http", "url": "https://example.com", "active": false,
        "config": {"basic_auth_user": "u", "basic_auth_pass": "s3cret"}}});
    ruptime_state::set_setting(db, "mcpWriteEnabled", &json!(false))
        .await
        .expect("setting");
    let (failed, text) = tool("create_monitor", new.clone()).await;
    assert!(failed && text.contains("Allow changes"), "{text}");
    ruptime_state::set_setting(db, "mcpWriteEnabled", &json!(true))
        .await
        .expect("setting");
    // New keys are read-only: the key also needs the mcp_write scope.
    let (failed, text) = tool("create_monitor", new.clone()).await;
    assert!(failed && text.contains("mcp_write"), "{text}");
    let key_id: i64 = key
        .strip_prefix("uk")
        .and_then(|k| k.split_once('_'))
        .and_then(|(id, _)| id.parse().ok())
        .expect("key id");
    sqlx::query("UPDATE api_keys SET scopes = '{rest_read,mcp_read,mcp_write}' WHERE id = $1")
        .bind(key_id)
        .execute(db)
        .await
        .expect("scopes");
    let (failed, text) = tool("create_monitor", new).await;
    assert!(!failed, "{text}");
    let audited: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM audit_log WHERE action = 'mcp.create_monitor' AND details->>'ok' = 'true' AND actor = $1",
    )
    .bind(format!("API key #{key_id}"))
    .fetch_one(db)
    .await
    .expect("audit");
    assert_eq!(audited, 1);
    // Without rest_read the same key is refused by the REST API.
    sqlx::query("UPDATE api_keys SET scopes = '{mcp_read,mcp_write}' WHERE id = $1")
        .bind(key_id)
        .execute(db)
        .await
        .expect("scopes");
    let (st, _, b) = call_with(app, "GET", "/api/info", &auth, None).await;
    assert_eq!(st, StatusCode::FORBIDDEN, "{}", String::from_utf8_lossy(&b));
    assert!(String::from_utf8_lossy(&b).contains("rest_read"));
    let created = json_of(text.as_bytes());
    let mid = created["id"].as_i64().expect("id");
    assert_eq!(created["config"]["basic_auth_pass"], "********");
    let (_, text) = tool(
        "update_monitor",
        json!({"id": mid, "changes": {"name": "mcp2", "config": {"basic_auth_pass": "********"}}}),
    )
    .await;
    assert_eq!(json_of(text.as_bytes())["name"], "mcp2");
    let stored = sqlx::query_scalar::<_, Value>(
        "SELECT config->'basic_auth_pass' FROM monitors WHERE id = $1",
    )
    .bind(mid)
    .fetch_one(db)
    .await
    .expect("row");
    assert_eq!(stored, "s3cret");
    assert!(!tool("resume_monitor", json!({"id": mid})).await.0);
    assert!(!tool("get_heartbeats", json!({"id": mid})).await.0);
    let (_, text) = tool("list_monitor_types", json!({"type": "http"})).await;
    assert!(json_of(text.as_bytes())["fields"].is_array());
    assert!(!tool("delete_monitor", json!({"id": mid})).await.0);
    assert!(tool("get_monitor", json!({"id": mid})).await.0, "deleted");
    ruptime_state::set_setting(db, "mcpWriteEnabled", &json!(false))
        .await
        .expect("setting");
    let (_, _, r) =
        mcp(json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {"name": "nope"}}))
            .await;
    assert_eq!(r["error"]["code"], -32602);
    let (_, _, r) = mcp(json!({"jsonrpc": "2.0", "id": 5, "method": "ping"})).await;
    assert_eq!(r["result"], json!({}));
    let (_, _, r) = mcp(json!({"jsonrpc": "2.0", "id": 6, "method": "server/discover"})).await;
    assert_eq!(r["error"]["code"], -32601);
    let (st, h, _) = call_with(app, "GET", "/mcp", &auth, None).await;
    assert_eq!(st, StatusCode::METHOD_NOT_ALLOWED);
    assert_eq!(h["allow"], "POST");
    let (st, _, _) = call_with(app, "GET", "/mcp", &[], None).await;
    assert_eq!(st, StatusCode::UNAUTHORIZED, "auth comes first");
    let bad_version = [auth[0], ("mcp-protocol-version", "1999-01-01")];
    let (st, _, _) = call_with(
        app,
        "POST",
        "/mcp",
        &bad_version,
        Some(json!({"jsonrpc": "2.0", "id": 7, "method": "ping"})),
    )
    .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let foreign = [
        auth[0],
        ("origin", "https://evil.example"),
        ("host", "up.example"),
    ];
    let (st, _, _) = call_with(
        app,
        "POST",
        "/mcp",
        &foreign,
        Some(json!({"jsonrpc": "2.0", "id": 8, "method": "ping"})),
    )
    .await;
    assert_eq!(st, StatusCode::FORBIDDEN);

    // MCP 2026-07-28 (stateless, per-request _meta + mirrored headers) on the same endpoint.
    let modern = |method: &'static str, name: Option<&'static str>, body: Value| {
        let mut h = vec![
            auth[0],
            ("mcp-protocol-version", "2026-07-28"),
            ("mcp-method", method),
        ];
        if let Some(n) = name {
            h.push(("mcp-name", n));
        }
        async move {
            let (st, _, b) = call_with(app, "POST", "/mcp", &h, Some(body)).await;
            (st, json_of(&b))
        }
    };
    let meta = json!({"io.modelcontextprotocol/protocolVersion": "2026-07-28", "io.modelcontextprotocol/clientCapabilities": {}});
    let (st, r) = modern(
        "server/discover",
        None,
        json!({"jsonrpc": "2.0", "id": 10, "method": "server/discover", "params": {"_meta": meta}}),
    )
    .await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(r["result"]["resultType"], "complete");
    assert_eq!(r["result"]["supportedVersions"], json!(["2026-07-28"]));
    assert!(r["result"]["capabilities"]["tools"].is_object());
    assert_eq!(
        r["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        "ruptime"
    );
    assert!(r["result"]["ttlMs"].is_u64() && r["result"]["cacheScope"] == "private");
    let (_, r) = modern(
        "tools/list",
        None,
        json!({"jsonrpc": "2.0", "id": 11, "method": "tools/list", "params": {"_meta": meta}}),
    )
    .await;
    assert_eq!(r["result"]["tools"].as_array().map(Vec::len), Some(22));
    assert_eq!(r["result"]["resultType"], "complete");
    // Mcp-Name may be base64-encoded ("get_info").
    let (st, r) = modern("tools/call", Some("=?base64?Z2V0X2luZm8=?="), json!({"jsonrpc": "2.0", "id": 12, "method": "tools/call", "params": {"name": "get_info", "arguments": {}, "_meta": meta}})).await;
    assert_eq!(st, StatusCode::OK, "{r}");
    assert_eq!(r["result"]["resultType"], "complete");
    assert!(
        json_of(
            r["result"]["content"][0]["text"]
                .as_str()
                .unwrap_or_default()
                .as_bytes()
        )["info"]
            .is_object()
    );
    let (st, r) = modern("tools/call", Some("get_monitors"), json!({"jsonrpc": "2.0", "id": 13, "method": "tools/call", "params": {"name": "get_info", "_meta": meta}})).await;
    assert_eq!(
        (st, r["error"]["code"].clone()),
        (StatusCode::BAD_REQUEST, json!(-32020))
    );
    let (st, r) = modern(
        "tools/list",
        None,
        json!({"jsonrpc": "2.0", "id": 14, "method": "tools/list", "params": {}}),
    )
    .await;
    assert_eq!(
        (st, r["error"]["code"].clone()),
        (StatusCode::BAD_REQUEST, json!(-32020)),
        "header without _meta"
    );
    let (st, r) = modern("tools/list", None, json!({"jsonrpc": "2.0", "id": 15, "method": "tools/list", "params": {"_meta": {"io.modelcontextprotocol/protocolVersion": "2025-11-25"}}})).await;
    assert_eq!(
        (st, r["error"]["code"].clone()),
        (StatusCode::BAD_REQUEST, json!(-32020)),
        "header/_meta mismatch"
    );
    let wrong = [
        auth[0],
        ("mcp-protocol-version", "2099-01-01"),
        ("mcp-method", "tools/list"),
    ];
    let (st, _, b) = call_with(app, "POST", "/mcp", &wrong, Some(json!({"jsonrpc": "2.0", "id": 16, "method": "tools/list", "params": {"_meta": {"io.modelcontextprotocol/protocolVersion": "2099-01-01"}}}))).await;
    let r = json_of(&b);
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(r["error"]["code"], -32022);
    assert_eq!(r["error"]["data"]["requested"], "2099-01-01");
    let (st, r) = modern(
        "initialize",
        None,
        json!({"jsonrpc": "2.0", "id": 17, "method": "initialize", "params": {"_meta": meta}}),
    )
    .await;
    assert_eq!(
        (st, r["error"]["code"].clone()),
        (StatusCode::NOT_FOUND, json!(-32601))
    );

    // The global API bucket (60/min) runs dry; rejected requests count too.
    let mut limited = false;
    for _ in 0..80 {
        let (st, _, b) = call_with(app, "GET", "/api/info", &[], None).await;
        if st == StatusCode::TOO_MANY_REQUESTS {
            assert_eq!(json_of(&b)["msg"], "Too frequently, try again later.");
            limited = true;
            break;
        }
    }
    assert!(limited);
    ruptime_state::set_setting(db, "apiEnabled", &json!(false))
        .await
        .expect("setting");
}

#[tokio::test]
async fn cloudflared_routes() {
    let _g = LOCK.lock().await;
    let ctx = setup().await;
    let db = &ctx.state.db;
    ruptime_state::set_setting(db, "disableAuth", &json!(false))
        .await
        .expect("setting");
    let (st, s) = ctx.call("GET", "/api/cloudflared", None).await;
    assert_eq!(st, StatusCode::OK);
    for k in ["installed", "running", "token", "message", "errorMessage"] {
        assert!(s.get(k).is_some(), "{k}");
    }
    // cloudflared is not installed on the test machines: the start fails like upstream's.
    let (st, s) = ctx
        .call(
            "POST",
            "/api/cloudflared/start",
            Some(json!({"token": "cloudflared service install abc"})),
        )
        .await;
    assert_eq!(st, StatusCode::OK);
    assert_eq!(s["token"], "cloudflared service install abc");
    if s["installed"] == false {
        assert_eq!(
            s["errorMessage"],
            "Cloudflared error: cloudflared is not found"
        );
        assert_eq!(s["running"], false);
    }
    let (st, s) = ctx
        .call(
            "POST",
            "/api/cloudflared/stop",
            Some(json!({"currentPassword": "wrong"})),
        )
        .await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    assert_eq!(s["error"], "Incorrect current password");
    let (st, _) = ctx.call("DELETE", "/api/cloudflared/token", None).await;
    assert_eq!(st, StatusCode::NO_CONTENT);
    let (_, s) = ctx.call("GET", "/api/cloudflared", None).await;
    assert_eq!(s["token"], Value::Null);
}

#[tokio::test]
async fn mcp_maintenance_incidents_resources_and_prompts() {
    let _g = LOCK.lock().await;
    let ctx = setup().await;
    let s = &ctx.state;
    let user: i64 = sqlx::query_scalar(
        "INSERT INTO users (username, password_hash) VALUES ($1, 'x') RETURNING id",
    )
    .bind(unique("mcpuser"))
    .fetch_one(&s.db)
    .await
    .expect("user");
    let writer = ruptime_auth::KeyAuth {
        user_id: user,
        key_id: 0,
        scopes: vec!["mcp_read".into(), "mcp_write".into()],
    };
    let reader = ruptime_auth::KeyAuth {
        scopes: vec!["mcp_read".into()],
        ..writer.clone()
    };
    ruptime_state::set_setting(&s.db, "mcpWriteEnabled", &json!(true))
        .await
        .expect("setting");
    let call = |caller: &ruptime_auth::KeyAuth, name: &'static str, args: Value| {
        let caller = caller.clone();
        async move {
            crate::mcp_tools::call(s, &caller, name, &args)
                .await
                .expect("known tool")
        }
    };

    let title = unique("mcp window");
    let denied = call(
        &reader,
        "create_maintenance",
        json!({"maintenance": {"title": title}}),
    )
    .await;
    assert!(denied.is_err_and(|e| e.to_string().contains("mcp_write")));
    let m = call(
        &writer,
        "create_maintenance",
        json!({"maintenance": {"title": title}}),
    )
    .await
    .expect("created");
    let mid = m["id"].as_i64().expect("id");
    assert_eq!(
        (m["strategy"].as_str(), m["active"].as_bool()),
        (Some("manual"), Some(true))
    );
    let bad = call(
        &writer,
        "update_maintenance",
        json!({"id": mid, "changes": {"strategy": "cron", "cron": "nope", "duration": 5}}),
    )
    .await;
    assert!(bad.is_err_and(|e| e.to_string().contains("cron")));
    call(&writer, "pause_maintenance", json!({"id": mid}))
        .await
        .expect("paused");
    let renamed = call(
        &writer,
        "update_maintenance",
        json!({"id": mid, "changes": {"title": "renamed"}}),
    )
    .await
    .expect("updated");
    assert_eq!(
        (renamed["title"].as_str(), renamed["active"].as_bool()),
        (Some("renamed"), Some(false))
    );
    let list = call(&reader, "list_maintenance", json!({}))
        .await
        .expect("list");
    let row = list
        .as_array()
        .expect("array")
        .iter()
        .find(|x| x["id"] == mid)
        .cloned()
        .expect("row");
    assert_eq!(row["active"], false);
    call(&writer, "delete_maintenance", json!({"id": mid}))
        .await
        .expect("deleted");

    let slug = unique("mcp-page").to_lowercase().replace(' ', "-");
    let mut conn = s.db.acquire().await.expect("conn");
    crate::status_pages::insert(&mut conn, "MCP page", &slug)
        .await
        .expect("page");
    drop(conn);
    let inc = call(
        &writer,
        "create_incident",
        json!({"slug": slug, "title": "Down", "content": "**db**"}),
    )
    .await
    .expect("incident");
    assert_eq!(
        (inc["style"].as_str(), inc["pin"].as_bool()),
        (Some("warning"), Some(true))
    );
    let iid = inc["id"].as_i64().expect("id");
    call(&writer, "resolve_incident", json!({"id": iid}))
        .await
        .expect("resolved");
    let incidents = call(&reader, "list_incidents", json!({"slug": slug}))
        .await
        .expect("list");
    assert_eq!(incidents[0]["resolved"], true);

    let read = |uri: String| async move {
        crate::mcp_tools::catalog(s, "resources/read", &json!({"uri": uri})).await
    };
    let page = read(format!("ruptime://status-page/{slug}"))
        .await
        .expect("page");
    let body = json_of(
        page["contents"][0]["text"]
            .as_str()
            .expect("text")
            .as_bytes(),
    );
    assert_eq!(body["incidents"][0]["id"], iid);
    let monitors = read("ruptime://monitors".into()).await.expect("monitors");
    assert!(
        json_of(
            monitors["contents"][0]["text"]
                .as_str()
                .expect("text")
                .as_bytes()
        )
        .is_array()
    );
    assert_eq!(
        read("ruptime://nope".into()).await.err().map(|e| e.0),
        Some(-32002)
    );
    let list = crate::mcp_tools::catalog(s, "resources/list", &json!({}))
        .await
        .expect("list");
    assert_eq!(list["resources"].as_array().map(Vec::len), Some(4));

    let prompt = crate::mcp_tools::catalog(
        s,
        "prompts/get",
        &json!({"name": "uptime_report", "arguments": {"days": "30"}}),
    )
    .await
    .expect("prompt");
    let text = prompt["messages"][0]["content"]["text"]
        .as_str()
        .expect("text");
    assert!(text.contains("last 30 days"), "{text}");
    let unknown = crate::mcp_tools::catalog(s, "prompts/get", &json!({"name": "x"})).await;
    assert_eq!(unknown.err().map(|e| e.0), Some(-32602));
    ruptime_state::set_setting(&s.db, "mcpWriteEnabled", &json!(false))
        .await
        .expect("setting");
}

#[tokio::test]
async fn notification_preview_renders_templates() {
    let ctx = setup().await;
    let (st, out) = ctx
        .call(
            "POST",
            "/api/notifications/preview",
            Some(json!({"name": "p", "provider": "echo", "config": {
                "slackTemplate": "{{ name }} is {{ status }}", "slackUseTemplate": true }})),
        )
        .await;
    assert_eq!(st, StatusCode::OK, "{out}");
    assert_eq!(
        out,
        json!([{"key": "slackTemplate", "output": "Example monitor is 🔴 Down"}])
    );
}

#[tokio::test]
async fn pause_links_confirm_then_work_once() {
    use sha2::Digest;
    let _g = LOCK.lock().await;
    let mut ctx = setup().await;
    let name = unique("pl");
    let (_, m) = ctx
        .call("POST", "/api/monitors", Some(json!({"name": name})))
        .await;
    let id = m["id"].as_i64().expect("id");
    let hash = |t: &str| -> String {
        sha2::Sha256::digest(t.as_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    for t in ["tok-a", "tok-b"] {
        sqlx::query("INSERT INTO pause_links (token_hash, monitor_id, expires_at) VALUES ($1, $2, now() + interval '1 day')")
            .bind(hash(t))
            .bind(id)
            .execute(&ctx.state.db)
            .await
            .expect("link");
    }
    let app = ctx.app.clone();
    let send = |method: &str, uri: &str, form: Option<&str>| {
        let req = Request::builder()
            .method(method)
            .uri(uri)
            .header("content-type", "application/x-www-form-urlencoded")
            .body(Body::from(form.unwrap_or_default().to_string()))
            .expect("request");
        let app = app.clone();
        async move {
            let res = app.oneshot(req).await.expect("response");
            let st = res.status();
            if st.is_success() {
                assert_eq!(res.headers()["cache-control"], "no-store");
            }
            let b = axum::body::to_bytes(res.into_body(), usize::MAX)
                .await
                .expect("body");
            (st, String::from_utf8_lossy(&b).into_owned())
        }
    };
    // GET only shows the choice (mail scanners prefetch links).
    let (st, html) = send("GET", "/pause/tok-a", None).await;
    assert!(st.is_success() && html.contains(&name) && html.contains("method=\"post\""));
    let (st, _) = send("POST", "/pause/tok-a", Some("hours=7")).await;
    assert_eq!(st, StatusCode::BAD_REQUEST);
    let (_, html) = send("POST", "/pause/tok-a", Some("hours=1")).await;
    assert!(html.contains("silenced for 1 hour"), "{html}");
    let windows: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM maintenance x JOIN monitor_maintenance mm ON mm.maintenance_id = x.id
         WHERE mm.monitor_id = $1 AND x.strategy = 'single' AND x.end_date > now() + interval '50 minutes'",
    )
    .bind(id)
    .fetch_one(&ctx.state.db)
    .await
    .expect("windows");
    assert_eq!(windows, 1);
    let (_, html) = send("POST", "/pause/tok-a", Some("hours=0")).await;
    assert!(html.contains("no longer valid"), "single use: {html}");
    let (_, html) = send("GET", "/pause/nope", None).await;
    assert!(html.contains("no longer valid"));
    ctx.commands();
    let (_, html) = send("POST", "/pause/tok-b", Some("hours=0")).await;
    assert!(html.contains("paused"), "{html}");
    assert!(ctx.commands().contains(&EngineCmd::Stop(id)));
    let audited: Vec<String> = sqlx::query_scalar(
        "SELECT action FROM audit_log WHERE target = $1 AND actor = 'Alert link' ORDER BY id",
    )
    .bind(id.to_string())
    .fetch_all(&ctx.state.db)
    .await
    .expect("audit");
    assert_eq!(audited, ["alert_link.silence", "alert_link.pause"]);
}
