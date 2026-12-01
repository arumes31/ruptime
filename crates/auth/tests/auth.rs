//! Integration tests against Postgres (database `agent_auth`, override with AUTH_TEST_DATABASE_URL).
use std::sync::Arc;

use axum::Router;
use axum::body::{Body, to_bytes};
use axum::http::{Request, StatusCode, header};
use ruptime_plugin::{MonitorRegistry, NotifierRegistry};
use ruptime_state::{AppState, Config};
use serde_json::{Value, json};
use tokio::sync::{Mutex, broadcast, mpsc};
use tower::ServiceExt;

static SERIAL: Mutex<()> = Mutex::const_new(());

async fn app() -> (Router, AppState) {
    let url = std::env::var("AUTH_TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:ruptime@localhost:55432/agent_auth".into());
    let db = ruptime_state::connect(&url).await.expect("connect test db");
    sqlx::query("TRUNCATE users, settings, sessions, api_keys CASCADE")
        .execute(&db)
        .await
        .expect("truncate");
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
        monitors: Arc::new(MonitorRegistry::from_types([])),
        notifiers: Arc::new(NotifierRegistry::from_providers([])),
        events: broadcast::channel(4).0,
        engine: mpsc::unbounded_channel().0,
        http: reqwest::Client::new(),
    };
    (ruptime_auth::router().with_state(state.clone()), state)
}

/// Sends a request; returns status, Set-Cookie header (if any) and JSON body (Null when empty).
async fn call(
    app: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Option<String>, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("x-forwarded-for", "10.0.0.1");
    if let Some(c) = cookie {
        req = req.header(header::COOKIE, c);
    }
    let req = match body {
        Some(b) => req
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(b.to_string())),
        None => req.body(Body::empty()),
    }
    .expect("request");
    let res = app.clone().oneshot(req).await.expect("response");
    let status = res.status();
    let set_cookie = res
        .headers()
        .get(header::SET_COOKIE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let bytes = to_bytes(res.into_body(), usize::MAX).await.expect("body");
    let json = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).expect("json body")
    };
    (status, set_cookie, json)
}

/// "ruptime_session=abc; HttpOnly; ..." -> "ruptime_session=abc"
fn cookie_pair(set_cookie: &str) -> String {
    set_cookie.split(';').next().unwrap_or_default().to_string()
}

async fn setup_admin(app: &Router) -> String {
    let (s, c, body) = call(
        app,
        "POST",
        "/api/auth/setup",
        None,
        Some(json!({"username": "admin", "password": "password123"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    cookie_pair(&c.expect("setup sets cookie"))
}

#[tokio::test]
async fn setup_login_me_logout() {
    let _g = SERIAL.lock().await;
    let (app, _) = app().await;

    let (s, _, st) = call(&app, "GET", "/api/auth/status", None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(st["setup_required"], true);

    let (s, _, body) = call(
        &app,
        "POST",
        "/api/auth/setup",
        None,
        Some(json!({"username": "admin", "password": "short"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST, "{body}");
    setup_admin(&app).await;
    let (s, _, _) = call(
        &app,
        "POST",
        "/api/auth/setup",
        None,
        Some(json!({"username": "x", "password": "password123"})),
    )
    .await;
    assert_eq!(s, StatusCode::CONFLICT);

    let (s, _, _) = call(&app, "GET", "/api/auth/me", None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);

    let (s, c, body) = call(
        &app,
        "POST",
        "/api/auth/login",
        None,
        Some(json!({"username": " admin ", "password": "password123", "remember": true})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{body}");
    assert_eq!(body["result"], "ok");
    let c = c.expect("cookie");
    assert!(
        c.contains("HttpOnly")
            && c.contains("SameSite=Lax")
            && c.contains("Path=/")
            && c.contains("Max-Age=604800"),
        "{c}"
    );
    let cookie = cookie_pair(&c);

    let (s, _, me) = call(&app, "GET", "/api/auth/me", Some(&cookie), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(me["username"], "admin");
    let (_, _, st) = call(&app, "GET", "/api/auth/status", Some(&cookie), None).await;
    assert_eq!(st["logged_in"], true, "{st}");

    let (s, c, _) = call(&app, "POST", "/api/auth/logout", Some(&cookie), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert!(c.expect("clears cookie").contains("Max-Age=0"));
    let (s, _, _) = call(&app, "GET", "/api/auth/me", Some(&cookie), None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn wrong_password_and_password_change() {
    let _g = SERIAL.lock().await;
    let (app, _) = app().await;
    let first = setup_admin(&app).await;

    for user in ["admin", "nobody"] {
        let (s, c, body) = call(
            &app,
            "POST",
            "/api/auth/login",
            None,
            Some(json!({"username": user, "password": "wrongpass"})),
        )
        .await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        assert!(c.is_none());
        assert_eq!(body["error"], "Incorrect username or password.");
    }

    let (_, c, _) = call(
        &app,
        "POST",
        "/api/auth/login",
        None,
        Some(json!({"username": "admin", "password": "password123"})),
    )
    .await;
    let second = cookie_pair(&c.expect("cookie"));
    let (s, _, body) = call(
        &app,
        "POST",
        "/api/auth/password",
        Some(&second),
        Some(json!({"current_password": "nope", "new_password": "newpassword1"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "Incorrect current password");
    let (s, _, _) = call(
        &app,
        "POST",
        "/api/auth/password",
        Some(&second),
        Some(json!({"current_password": "password123", "new_password": "newpassword1"})),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _, _) = call(&app, "GET", "/api/auth/me", Some(&first), None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "other sessions revoked");
    let (s, _, _) = call(&app, "GET", "/api/auth/me", Some(&second), None).await;
    assert_eq!(s, StatusCode::OK, "current session kept");
    let (s, _, _) = call(
        &app,
        "POST",
        "/api/auth/login",
        None,
        Some(json!({"username": "admin", "password": "newpassword1"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
}

fn code(secret: &str, offset: i64) -> String {
    let totp = totp_rs::Builder::new()
        .with_secret(totp_rs::Secret::try_from_base32(secret).expect("b32"))
        .build()
        .expect("totp");
    let now = chrono::Utc::now().timestamp() + offset;
    totp.generate(now as u64).to_string()
}

#[tokio::test]
async fn twofa_flow() {
    let _g = SERIAL.lock().await;
    let (app, _) = app().await;
    let cookie = setup_admin(&app).await;

    let (s, _, _) = call(
        &app,
        "POST",
        "/api/auth/2fa/prepare",
        Some(&cookie),
        Some(json!({"password": "bad"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, setup) = call(
        &app,
        "POST",
        "/api/auth/2fa/prepare",
        Some(&cookie),
        Some(json!({"password": "password123"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{setup}");
    let secret = setup["secret"].as_str().expect("secret").to_string();
    assert!(
        setup["uri"]
            .as_str()
            .expect("uri")
            .starts_with("otpauth://totp/ruptime:admin?"),
        "{setup}"
    );

    let (_, _, v) = call(
        &app,
        "POST",
        "/api/auth/2fa/verify",
        Some(&cookie),
        Some(json!({"token": code(&secret, 0)})),
    )
    .await;
    assert_eq!(v["valid"], true);
    let (_, _, v) = call(
        &app,
        "POST",
        "/api/auth/2fa/verify",
        Some(&cookie),
        Some(json!({"token": "000000x"})),
    )
    .await;
    assert_eq!(v["valid"], false);

    let (s, _, _) = call(
        &app,
        "POST",
        "/api/auth/2fa/enable",
        Some(&cookie),
        Some(json!({"password": "password123", "token": "123"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, body) = call(
        &app,
        "POST",
        "/api/auth/2fa/enable",
        Some(&cookie),
        Some(json!({"password": "password123", "token": code(&secret, 0)})),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT, "{body}");

    let creds = json!({"username": "admin", "password": "password123"});
    let (s, c, body) = call(&app, "POST", "/api/auth/login", None, Some(creds.clone())).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(body["result"], "two_factor_required");
    assert!(c.is_none());

    let with = |t: String| json!({"username": "admin", "password": "password123", "token": t});
    let (s, _, _) = call(
        &app,
        "POST",
        "/api/auth/login",
        None,
        Some(with("999999".into())),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let token = code(&secret, 0);
    let (s, c, _) = call(
        &app,
        "POST",
        "/api/auth/login",
        None,
        Some(with(token.clone())),
    )
    .await;
    assert_eq!(s, StatusCode::OK);
    assert!(c.is_some());
    let (s, _, body) = call(
        &app,
        "POST",
        "/api/auth/login",
        None,
        Some(with(token.clone())),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "token reuse rejected");
    assert_eq!(body["error"], "Invalid Token!");
    let (s, _, _) = call(
        &app,
        "POST",
        "/api/auth/login",
        None,
        Some(with(format!("{token} "))),
    )
    .await;
    assert_eq!(
        s,
        StatusCode::UNAUTHORIZED,
        "reuse with different spelling rejected"
    );

    let (s, _, _) = call(
        &app,
        "POST",
        "/api/auth/2fa/disable",
        Some(&cookie),
        Some(json!({"password": "password123", "token": code(&secret, 30)})),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, _, body) = call(&app, "POST", "/api/auth/login", None, Some(creds)).await;
    assert_eq!(body["result"], "ok");
}

#[tokio::test]
async fn api_keys() {
    let _g = SERIAL.lock().await;
    let (app, state) = app().await;
    let cookie = setup_admin(&app).await;

    let (s, _, k) = call(
        &app,
        "POST",
        "/api/api-keys",
        Some(&cookie),
        Some(json!({"name": "prom"})),
    )
    .await;
    assert_eq!(s, StatusCode::OK, "{k}");
    let key = k["key"].as_str().expect("key").to_string();
    let id = k["id"].as_i64().expect("id");
    assert!(key.starts_with(&format!("uk{id}_")));
    let user_id = sqlx::query_scalar::<_, i64>("SELECT id FROM users")
        .fetch_one(&state.db)
        .await
        .expect("user");
    assert_eq!(
        ruptime_auth::verify_api_key(&state.db, &key).await,
        Some(user_id)
    );
    assert_eq!(
        ruptime_auth::verify_api_key(&state.db, &format!("{key}x")).await,
        None
    );
    assert_eq!(
        ruptime_auth::verify_api_key(&state.db, "garbage").await,
        None
    );
    assert_eq!(
        ruptime_state::get_setting(&state.db, "apiKeysEnabled")
            .await
            .expect("setting"),
        Some(json!(true))
    );

    let (_, _, list) = call(&app, "GET", "/api/api-keys", Some(&cookie), None).await;
    assert_eq!(list[0]["name"], "prom");
    assert!(list[0]["key"].is_null(), "secret is shown only once");

    let (s, _, _) = call(
        &app,
        "POST",
        &format!("/api/api-keys/{id}/disable"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    assert_eq!(ruptime_auth::verify_api_key(&state.db, &key).await, None);
    call(
        &app,
        "POST",
        &format!("/api/api-keys/{id}/enable"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(
        ruptime_auth::verify_api_key(&state.db, &key).await,
        Some(user_id)
    );

    sqlx::query("UPDATE api_keys SET expires = now() - interval '1 minute'")
        .execute(&state.db)
        .await
        .expect("expire");
    assert_eq!(
        ruptime_auth::verify_api_key(&state.db, &key).await,
        None,
        "expired key"
    );

    let (s, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/api-keys/{id}"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _, _) = call(
        &app,
        "DELETE",
        &format!("/api/api-keys/{id}"),
        Some(&cookie),
        None,
    )
    .await;
    assert_eq!(s, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn settings_and_disable_auth() {
    let _g = SERIAL.lock().await;
    let (app, _) = app().await;
    let cookie = setup_admin(&app).await;

    let (s, _, st) = call(&app, "GET", "/api/settings", Some(&cookie), None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(st["keepDataPeriodDays"], 365);
    assert_eq!(st["tlsExpiryNotifyDays"], json!([7, 14, 21]));
    assert_eq!(st["entryPage"], "dashboard");

    let (s, _, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        Some(json!({"settings": {"primaryBaseURL": "https://ruptime.example"}})),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, _, st) = call(&app, "GET", "/api/settings", Some(&cookie), None).await;
    assert_eq!(st["primaryBaseURL"], "https://ruptime.example");

    let (s, _, body) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        Some(json!({"settings": {"disableAuth": true}})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(body["error"], "Incorrect current password");
    let (s, _, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        Some(json!({"settings": {"disableAuth": true}, "current_password": "wrong"})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let (s, _, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        Some(json!({"settings": {"disableAuth": true}, "current_password": "password123"})),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);

    // Auth disabled: no cookie needed, the first user is used.
    let (s, _, me) = call(&app, "GET", "/api/auth/me", None, None).await;
    assert_eq!(s, StatusCode::OK);
    assert_eq!(me["username"], "admin");
    // Re-enabling needs no password (upstream).
    let (s, _, _) = call(
        &app,
        "PUT",
        "/api/settings",
        None,
        Some(json!({"settings": {"disableAuth": false}})),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _, _) = call(&app, "GET", "/api/auth/me", None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
}

/// Fires 25 bad logins at once; returns how many got 429.
async fn burst(app: &Router, xff: impl Fn(usize) -> Vec<String>, socket: Option<&str>) -> usize {
    let mut tasks = Vec::new();
    for i in 0..25 {
        let builder = xff(i)
            .into_iter()
            .fold(Request::builder(), |b, v| b.header("x-forwarded-for", v));
        let mut req = builder
            .method("POST")
            .uri("/api/auth/login")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(
                json!({"username": "a", "password": "b"}).to_string(),
            ))
            .expect("request");
        if let Some(ip) = socket {
            let addr: std::net::SocketAddr = format!("{ip}:1234").parse().expect("addr");
            req.extensions_mut()
                .insert(axum::extract::ConnectInfo(addr));
        }
        tasks.push(tokio::spawn(app.clone().oneshot(req)));
    }
    let mut limited = 0;
    for t in tasks {
        let st = t.await.expect("join").expect("response").status();
        if st == StatusCode::TOO_MANY_REQUESTS {
            limited += 1;
        }
    }
    limited
}

// Port of upstream test-better-auth-xff-rate-limit.ts (GHSA-gr3j-4pc8-v9q7). Requests are concurrent
// because debug-build argon2 is slower than the 3 s refill of one token.
#[tokio::test]
async fn login_rate_limit_not_bypassed_by_xff() {
    let _g = SERIAL.lock().await;
    let (app, state) = app().await;
    // No proxy: rotating X-Forwarded-For is ignored, the socket address counts.
    assert!(burst(&app, |i| vec![format!("10.0.0.{i}")], Some("203.0.113.10")).await >= 1);
    assert!(
        burst(
            &app,
            |i| vec![format!("10.0.0.{i}, 192.168.1.1")],
            Some("203.0.113.11")
        )
        .await
            >= 1
    );
    // Behind a proxy: the client-controlled left part rotates, the proxy-appended hop does not.
    ruptime_state::set_setting(&state.db, "trustProxy", &json!(true))
        .await
        .expect("set");
    assert!(
        burst(
            &app,
            |i| vec![format!("10.0.0.{i}, 198.51.100.7")],
            Some("127.0.0.1")
        )
        .await
            >= 1
    );
    // Several header lines: the proxy's hop is the last entry of the last line.
    assert!(
        burst(
            &app,
            |i| vec![format!("10.0.1.{i}"), "10.9.9.9, 198.51.100.8".into()],
            Some("127.0.0.1")
        )
        .await
            >= 1
    );
}
