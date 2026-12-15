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
/// Each `app()` gets its own client address, so one test's logins do not drain another's rate limit.
static CLIENT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
const LEAKED: &str = "pwnedpassword1";

/// Stand-in for the Have I Been Pwned range API: knows exactly one leaked password.
async fn leak_mock() -> String {
    use sha1::Digest;
    let hex: String = sha1::Sha1::digest(LEAKED.as_bytes())
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect();
    let (prefix, suffix) = (hex[..5].to_string(), hex[5..].to_string());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}/range/", listener.local_addr().expect("addr"));
    let mock = Router::new().route(
        "/range/{prefix}",
        axum::routing::get(
            move |axum::extract::Path(p): axum::extract::Path<String>,
                  headers: axum::http::HeaderMap| async move {
                assert_eq!(
                    headers.get("add-padding").map(|v| v.as_bytes()),
                    Some(&b"true"[..])
                );
                if p == prefix {
                    format!("0000000000000000000000000000000000A:0\r\n{suffix}:7\r\n")
                } else {
                    String::new()
                }
            },
        ),
    );
    tokio::spawn(async move { axum::serve(listener, mock).await });
    base
}

async fn app() -> (Router, AppState) {
    CLIENT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    ruptime_auth::test_hooks::set_leak_check_url(Some(leak_mock().await));
    ruptime_auth::test_hooks::set_setup_window(std::time::Duration::from_secs(600));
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
    call_with(app, method, path, cookie, body, &[]).await
}

async fn call_with(
    app: &Router,
    method: &str,
    path: &str,
    cookie: Option<&str>,
    body: Option<Value>,
    headers: &[(&str, &str)],
) -> (StatusCode, Option<String>, Value) {
    let mut req = Request::builder()
        .method(method)
        .uri(path)
        .header("x-forwarded-for", "10.0.0.1");
    for (k, v) in headers {
        req = req.header(*k, *v);
    }
    if let Some(c) = cookie {
        req = req.header(header::COOKIE, c);
    }
    let client = CLIENT.load(std::sync::atomic::Ordering::SeqCst);
    let addr: std::net::SocketAddr = format!("192.0.2.{client}:1234").parse().expect("addr");
    let req = req.extension(axum::extract::ConnectInfo(addr));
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

    // CSRF: a cookie-authenticated write from a sibling subdomain (same-site) is refused.
    for (site, want) in [
        ("same-site", StatusCode::FORBIDDEN),
        ("cross-site", StatusCode::FORBIDDEN),
        ("same-origin", StatusCode::NO_CONTENT),
    ] {
        let h = [("sec-fetch-site", site)];
        let (s, _, _) = call_with(
            &app,
            "POST",
            "/api/auth/logout-others",
            Some(&cookie),
            None,
            &h,
        )
        .await;
        assert_eq!(s, want, "{site}");
    }
    let h = [("sec-fetch-site", "same-site")];
    let (s, _, _) = call_with(&app, "GET", "/api/auth/me", Some(&cookie), None, &h).await;
    assert_eq!(s, StatusCode::OK, "reads stay allowed");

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
    // next step: never the code that enable just used up, also across a step boundary
    let token = code(&secret, 30);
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

    // any accepted code other than the one login used up
    let now = code(&secret, 0);
    let disable_code = if now == token { code(&secret, 30) } else { now };
    let (s, _, _) = call(
        &app,
        "POST",
        "/api/auth/2fa/disable",
        Some(&cookie),
        Some(json!({"password": "password123", "token": disable_code})),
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

    // Upstream: an expiry in the past is dropped on creation, a future one is kept.
    let (_, _, past) = call(
        &app,
        "POST",
        "/api/api-keys",
        Some(&cookie),
        Some(json!({"name": "past", "expires": "2001-01-01T00:00:00Z"})),
    )
    .await;
    assert!(past["expires"].is_null(), "{past}");
    assert_eq!(
        ruptime_auth::verify_api_key(&state.db, past["key"].as_str().expect("key")).await,
        Some(user_id)
    );
    let (_, _, future) = call(
        &app,
        "POST",
        "/api/api-keys",
        Some(&cookie),
        Some(json!({"name": "future", "expires": "2999-01-01T00:00:00Z"})),
    )
    .await;
    assert_eq!(future["expires"], "2999-01-01T00:00:00Z");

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
    let (_, c, _) = call(
        &app,
        "POST",
        "/api/auth/login",
        None,
        Some(json!({"username": "admin", "password": "password123"})),
    )
    .await;
    let other = cookie_pair(&c.expect("cookie"));
    // Re-enabling needs no password (upstream) and logs out every other session (GHSA-23q2-5gf8-gjpp).
    let (s, _, _) = call(
        &app,
        "PUT",
        "/api/settings",
        Some(&cookie),
        Some(json!({"settings": {"disableAuth": false}})),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _, _) = call(&app, "GET", "/api/auth/me", None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    let (s, _, _) = call(&app, "GET", "/api/auth/me", Some(&other), None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "other sessions revoked");
    let (s, _, _) = call(&app, "GET", "/api/auth/me", Some(&cookie), None).await;
    assert_eq!(s, StatusCode::OK, "the session that switched auth on stays");
}

#[tokio::test]
async fn settings_allow_list_and_timezone() {
    let _g = SERIAL.lock().await;
    let (app, state) = app().await;
    let cookie = setup_admin(&app).await;
    for (k, v) in [
        ("jwtSecret", json!("s3cret")),
        ("webpushPrivateVapidKey", json!("priv")),
        ("apiKeysEnabled", json!(true)),
        ("initServerTimezone", json!(true)),
    ] {
        ruptime_state::set_setting(&state.db, k, &v)
            .await
            .expect("set");
    }
    let put = |settings: Value| {
        let (app, cookie) = (app.clone(), cookie.clone());
        async move {
            call(
                &app,
                "PUT",
                "/api/settings",
                Some(&cookie),
                Some(json!({"settings": settings})),
            )
            .await
        }
    };
    let (s, _, _) = put(
        json!({"jwtSecret": "overwritten", "apiKeysEnabled": false, "madeUp": 1,
        "steamAPIKey": "k", "serverTimezone": "Europe/Berlin"}),
    )
    .await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (_, _, st) = call(&app, "GET", "/api/settings", Some(&cookie), None).await;
    for hidden in [
        "jwtSecret",
        "webpushPrivateVapidKey",
        "apiKeysEnabled",
        "initServerTimezone",
        "madeUp",
    ] {
        assert!(st.get(hidden).is_none(), "{hidden} leaked: {st}");
    }
    assert_eq!(st["steamAPIKey"], "k");
    assert_eq!(
        st["serverTimezone"],
        ruptime_engine::server_timezone(&state.db).await
    );
    let stored = |k: &'static str| {
        let db = state.db.clone();
        async move { ruptime_state::get_setting(&db, k).await.expect("get") }
    };
    assert_eq!(
        stored("jwtSecret").await,
        Some(json!("s3cret")),
        "internal key not writable"
    );
    assert_eq!(stored("apiKeysEnabled").await, Some(json!(true)));
    assert_eq!(stored("madeUp").await, None);
    assert_eq!(stored("serverTimezone").await, Some(json!("Europe/Berlin")));

    for bad in [json!("Mars/Base"), json!(5)] {
        let (s, _, body) = put(json!({"serverTimezone": bad, "steamAPIKey": "changed"})).await;
        assert_eq!(s, StatusCode::BAD_REQUEST);
        assert_eq!(body["error"], "Invalid timezone");
    }
    assert_eq!(
        stored("steamAPIKey").await,
        Some(json!("k")),
        "rejected PUT wrote nothing"
    );
}

#[tokio::test]
async fn setup_expires_after_the_window() {
    let _g = SERIAL.lock().await;
    let (app, _) = app().await;
    let creds = json!({"username": "admin", "password": "password123"});
    ruptime_auth::test_hooks::set_setup_window(std::time::Duration::from_millis(100));
    // Setup was never offered yet: the clock has not started.
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let (_, _, st) = call(&app, "GET", "/api/auth/status", None, None).await;
    assert_eq!(st["setup_required"], true);
    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
    let (s, _, body) = call(&app, "POST", "/api/auth/setup", None, Some(creds.clone())).await;
    let (_, _, st) = call(&app, "GET", "/api/auth/status", None, None).await;
    ruptime_auth::test_hooks::set_setup_window(std::time::Duration::from_secs(600));
    assert_eq!(s, StatusCode::FORBIDDEN);
    assert_eq!(
        body["error"],
        "Setup has expired. Please restart the server"
    );
    assert_eq!(
        st["setup_required"], false,
        "upstream needSetup is false once expired"
    );
    let (s, _, _) = call(&app, "POST", "/api/auth/setup", None, Some(creds)).await;
    assert_eq!(
        s,
        StatusCode::OK,
        "a fresh window (server restart) allows setup again"
    );
}

#[tokio::test]
async fn leaked_passwords_are_rejected() {
    let _g = SERIAL.lock().await;
    let (app, _) = app().await;
    let (s, _, body) = call(
        &app,
        "POST",
        "/api/auth/setup",
        None,
        Some(json!({"username": "admin", "password": LEAKED})),
    )
    .await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    assert_eq!(
        body["error"],
        "The password you entered has been compromised. Please choose a different password."
    );
    let cookie = setup_admin(&app).await;
    let change = |new: &'static str| {
        let (app, cookie) = (app.clone(), cookie.clone());
        async move {
            call(
                &app,
                "POST",
                "/api/auth/password",
                Some(&cookie),
                Some(json!({"current_password": "password123", "new_password": new})),
            )
            .await
            .0
        }
    };
    assert_eq!(change(LEAKED).await, StatusCode::BAD_REQUEST);
    // A lookup that fails never blocks.
    ruptime_auth::test_hooks::set_leak_check_url(Some("http://127.0.0.1:9/range/".into()));
    assert_eq!(change(LEAKED).await, StatusCode::NO_CONTENT);
}

#[tokio::test]
async fn cookie_is_secure_over_https() {
    let _g = SERIAL.lock().await;
    let (app, state) = app().await;
    setup_admin(&app).await;
    let secure = |headers: &'static [(&'static str, &'static str)]| {
        let app = app.clone();
        async move {
            let creds = json!({"username": "admin", "password": "password123"});
            let (s, c, _) =
                call_with(&app, "POST", "/api/auth/login", None, Some(creds), headers).await;
            assert_eq!(s, StatusCode::OK);
            c.expect("cookie").contains("; Secure")
        }
    };
    assert!(!secure(&[]).await);
    assert!(secure(&[("origin", "https://ruptime.example")]).await);
    assert!(
        !secure(&[
            ("origin", "http://ruptime.example"),
            ("x-forwarded-proto", "https")
        ])
        .await
    );
    assert!(
        !secure(&[("x-forwarded-proto", "https")]).await,
        "client-controlled header without trustProxy"
    );
    ruptime_state::set_setting(&state.db, "trustProxy", &json!(true))
        .await
        .expect("set");
    assert!(secure(&[("x-forwarded-proto", "https, http")]).await);
    assert!(!secure(&[("x-forwarded-proto", "http")]).await);
}

#[tokio::test]
async fn library_helpers_for_cli_and_metrics() {
    let _g = SERIAL.lock().await;
    let (app, state) = app().await;
    let db = &state.db;
    assert!(
        ruptime_auth::reset_password(db, None, "newpassword1")
            .await
            .is_err(),
        "no user yet"
    );
    let cookie = setup_admin(&app).await;

    assert!(
        ruptime_auth::verify_password(db, " admin ", "password123")
            .await
            .expect("verify")
    );
    assert!(
        !ruptime_auth::verify_password(db, "admin", "wrong")
            .await
            .expect("verify")
    );
    assert!(
        !ruptime_auth::verify_password(db, "nobody", "password123")
            .await
            .expect("verify")
    );
    // A password alone never passes for an account with 2FA.
    sqlx::query("UPDATE users SET twofa_enabled = TRUE WHERE username = 'admin'")
        .execute(db)
        .await
        .expect("2fa on");
    assert!(
        !ruptime_auth::verify_password(db, "admin", "password123")
            .await
            .expect("verify")
    );
    sqlx::query("UPDATE users SET twofa_enabled = FALSE WHERE username = 'admin'")
        .execute(db)
        .await
        .expect("2fa off");

    assert!(
        ruptime_auth::reset_password(db, Some("nobody"), "newpassword1")
            .await
            .is_err()
    );
    assert!(
        ruptime_auth::reset_password(db, None, "short")
            .await
            .is_err()
    );
    assert_eq!(
        ruptime_auth::reset_password(db, None, "newpassword1")
            .await
            .expect("reset"),
        "admin"
    );
    assert!(
        ruptime_auth::verify_password(db, "admin", "newpassword1")
            .await
            .expect("verify")
    );
    let (s, _, _) = call(&app, "GET", "/api/auth/me", Some(&cookie), None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "reset revokes sessions");

    sqlx::query("UPDATE users SET twofa_enabled = TRUE, twofa_secret = 'JBSWY3DPEHPK3PXP'")
        .execute(db)
        .await
        .expect("2fa on");
    assert_eq!(
        ruptime_auth::remove_2fa(db, Some("admin"))
            .await
            .expect("remove"),
        "admin"
    );
    let (on, secret): (bool, Option<String>) =
        sqlx::query_as("SELECT twofa_enabled, twofa_secret FROM users")
            .fetch_one(db)
            .await
            .expect("row");
    assert_eq!((on, secret), (false, None));

    // Without the env variables this is a no-op, and never adds a second user.
    ruptime_auth::ensure_initial_admin(db)
        .await
        .expect("initial admin");
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(db)
        .await
        .expect("count");
    assert_eq!(users, 1);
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

#[tokio::test]
async fn double_check_password_uses_the_session_user() {
    let _g = SERIAL.lock().await;
    let (app, state) = app().await;
    let cookie = setup_admin(&app).await;
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(header::COOKIE, cookie.parse().expect("cookie header"));
    assert!(ruptime_auth::has_session_cookie(&headers));
    let check = |pw: &'static str| ruptime_auth::double_check_password(&state.db, &headers, pw);
    assert_eq!(check("password123").await.expect("db"), Ok(()));
    assert_eq!(
        check("wrong-password").await.expect("db"),
        Err("Incorrect current password".into())
    );
    let none = axum::http::HeaderMap::new();
    assert!(!ruptime_auth::has_session_cookie(&none));
    assert!(
        ruptime_auth::double_check_password(&state.db, &none, "password123")
            .await
            .expect("db")
            .is_err()
    );
}

#[tokio::test]
async fn imported_upstream_hashes_log_in_and_are_upgraded() {
    let _g = SERIAL.lock().await;
    let (app, state) = app().await;
    setup_admin(&app).await;
    // bcrypt from upstream server/password-hash.js, better-auth scrypt `salt:key`; both for "password123".
    let hashes = [
        "$2a$10$iPAbh/2dySwygBqNXCXNDOW0g6zPTnqC8Mr6wWvE2NiEWERnIMyIS",
        "0123456789abcdef0123456789abcdef:e8b256b6f9f4b1641136a66d4a26ba41a47b6c8c9bad6aa4145559ffda45ece1f0f16dec8482a3e5545feada0ba62f2b05eeb943b750c9396874e1762c78d27d",
        "sha1$a1b2c3d4$1$1393490cbf0ee65b21b1cad4bb7a63933068841c",
    ];
    for (i, hash) in hashes.iter().enumerate() {
        let name = format!("imported{i}");
        sqlx::query("INSERT INTO users (username, password_hash) VALUES ($1, $2)")
            .bind(&name)
            .bind(hash)
            .execute(&state.db)
            .await
            .expect("insert");
        let login = |pw: &'static str| {
            call(
                &app,
                "POST",
                "/api/auth/login",
                None,
                Some(json!({"username": name.clone(), "password": pw})),
            )
        };
        let (s, _, _) = login("wrong-password").await;
        assert_eq!(s, StatusCode::UNAUTHORIZED);
        let (s, _, body) = login("password123").await;
        assert_eq!(s, StatusCode::OK, "{body}");
        let stored: String =
            sqlx::query_scalar("SELECT password_hash FROM users WHERE username = $1")
                .bind(&name)
                .fetch_one(&state.db)
                .await
                .expect("hash");
        assert!(stored.starts_with("$argon2"), "{stored}");
        let (s, _, _) = login("password123").await;
        assert_eq!(s, StatusCode::OK, "argon2 hash works afterwards");
    }
}

#[tokio::test]
async fn imported_better_auth_key_rows_never_match_the_uk_format() {
    let _g = SERIAL.lock().await;
    let (app, state) = app().await;
    setup_admin(&app).await;
    let key = "imported-better-auth-key";
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO api_keys (user_id, name, key_hash, active)          SELECT id, 'imported', $1, TRUE FROM users ORDER BY id LIMIT 1 RETURNING id",
    )
    .bind(ruptime_auth::better_auth_key_hash(key))
    .fetch_one(&state.db)
    .await
    .expect("insert key");
    assert!(ruptime_auth::verify_api_key(&state.db, key).await.is_some());
    assert!(
        ruptime_auth::verify_api_key(&state.db, &format!("uk{id}_anything"))
            .await
            .is_none()
    );
}

#[tokio::test]
async fn session_list_revoke_and_audit() {
    let _g = SERIAL.lock().await;
    let (app, state) = app().await;
    let first = setup_admin(&app).await;
    let (_, c, _) = call(
        &app,
        "POST",
        "/api/auth/login",
        None,
        Some(json!({"username": "admin", "password": "password123"})),
    )
    .await;
    let second = cookie_pair(&c.expect("cookie"));

    let (s, _, body) = call(&app, "GET", "/api/auth/sessions", Some(&second), None).await;
    assert_eq!(s, StatusCode::OK);
    let list = body["sessions"].as_array().expect("sessions").clone();
    assert_eq!(list.len(), 2, "{body}");
    assert_eq!(list.iter().filter(|x| x["current"] == true).count(), 1);
    let other = list
        .iter()
        .find(|x| x["current"] == false)
        .and_then(|x| x["id"].as_str())
        .expect("other id")
        .to_string();
    assert_eq!(other.len(), 16);

    let (s, _, _) = call(&app, "DELETE", "/api/auth/sessions/zz", Some(&second), None).await;
    assert_eq!(s, StatusCode::BAD_REQUEST);
    let path = format!("/api/auth/sessions/{other}");
    let (s, _, _) = call(&app, "DELETE", &path, Some(&second), None).await;
    assert_eq!(s, StatusCode::NO_CONTENT);
    let (s, _, _) = call(&app, "GET", "/api/auth/me", Some(&first), None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED, "that device is logged out");
    let (s, _, _) = call(&app, "DELETE", &path, Some(&second), None).await;
    assert_eq!(s, StatusCode::NOT_FOUND);

    let (s, _, body) = call(&app, "GET", "/api/audit-log?limit=10", Some(&second), None).await;
    assert_eq!(s, StatusCode::OK);
    let actions: Vec<&str> = body["entries"]
        .as_array()
        .expect("entries")
        .iter()
        .filter_map(|e| e["action"].as_str())
        .collect();
    assert_eq!(actions[..2], ["session.revoke", "login"], "{body}");
    let (s, _, _) = call(&app, "GET", "/api/audit-log", None, None).await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    drop(state);
}

/// Stand-in for login.microsoftonline.com: the token endpoint returns whatever `id_token` claims the
/// test put into `answer` (unsigned, like the real flow checks nothing but the claims).
async fn entra_mock(answer: Arc<std::sync::Mutex<Value>>) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let base = format!("http://{}", listener.local_addr().expect("addr"));
    let b = base.clone();
    let mock = Router::new()
        .route(
            "/tid-1/v2.0/.well-known/openid-configuration",
            axum::routing::get(move || {
                let b = b.clone();
                async move {
                    axum::Json(json!({"issuer": "https://login.microsoftonline.com/{tenantid}/v2.0",
                        "authorization_endpoint": format!("{b}/authorize"), "token_endpoint": format!("{b}/token")}))
                }
            }),
        )
        .route(
            "/token",
            axum::routing::post(move || {
                let answer = answer.clone();
                async move {
                    use base64::Engine;
                    let enc = |v: &Value| {
                        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(v.to_string())
                    };
                    let claims = answer.lock().expect("answer").clone();
                    axum::Json(json!({"id_token": format!("{}.{}.sig", enc(&json!({"alg": "RS256"})), enc(&claims))}))
                }
            }),
        );
    tokio::spawn(async move { axum::serve(listener, mock).await });
    base
}

/// GET with optional cookie: status, Location and every Set-Cookie pair.
async fn get_raw(
    app: &Router,
    path: &str,
    cookie: Option<&str>,
) -> (StatusCode, String, Vec<String>) {
    let mut req = Request::builder().uri(path);
    if let Some(c) = cookie {
        req = req.header(header::COOKIE, c);
    }
    let client = CLIENT.load(std::sync::atomic::Ordering::SeqCst);
    let addr: std::net::SocketAddr = format!("192.0.2.{client}:1234").parse().expect("addr");
    let req = req
        .extension(axum::extract::ConnectInfo(addr))
        .body(Body::empty())
        .expect("request");
    let res = app.clone().oneshot(req).await.expect("response");
    let loc = res
        .headers()
        .get(header::LOCATION)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_string();
    let cookies = res
        .headers()
        .get_all(header::SET_COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .map(cookie_pair)
        .collect();
    (res.status(), loc, cookies)
}

#[tokio::test]
async fn entra_sign_in() {
    let _g = SERIAL.lock().await;
    let (app, state) = app().await;
    let answer = Arc::new(std::sync::Mutex::new(Value::Null));
    let base = entra_mock(answer.clone()).await;

    // Off: no routes, no button.
    ruptime_auth::test_hooks::set_entra(None, "", "", "");
    assert_eq!(
        get_raw(&app, "/auth/entra/login", None).await.0,
        StatusCode::NOT_FOUND
    );
    let (_, _, st) = call(&app, "GET", "/api/auth/status", None, None).await;
    assert_eq!(st["entra_enabled"], false);

    ruptime_auth::test_hooks::set_entra(Some(&base), "tid-1", "client-1", "Ruptime.Admin");
    let (_, _, st) = call(&app, "GET", "/api/auth/status", None, None).await;
    assert_eq!(st["entra_enabled"], true);
    setup_admin(&app).await;

    // One full round trip; returns the callback's Location and the session cookie (if any).
    let sign_in = |oid: &'static str, upn: &'static str, roles: Value| {
        let (app, answer, base) = (app.clone(), answer.clone(), base.clone());
        async move {
            // A fresh client address per round trip: login and callback count toward the per-IP limit.
            CLIENT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            let (s, loc, cookies) = get_raw(&app, "/auth/entra/login", None).await;
            assert_eq!(s, StatusCode::FOUND);
            assert!(loc.starts_with(&format!("{base}/authorize?")), "{loc}");
            let url = reqwest::Url::parse(&loc).expect("url");
            let q = |k: &str| {
                url.query_pairs()
                    .find(|(n, _)| n == k)
                    .map(|(_, v)| v.into_owned())
                    .unwrap_or_default()
            };
            assert_eq!(q("code_challenge_method"), "S256");
            let now = chrono::Utc::now().timestamp();
            *answer.lock().expect("answer") = json!({"iss": "https://login.microsoftonline.com/tid-1/v2.0",
                "aud": "client-1", "tid": "tid-1", "oid": oid, "preferred_username": upn,
                "exp": now + 600, "nonce": q("nonce"), "roles": roles});
            let flow = cookies.first().cloned().expect("flow cookie");
            let path = format!("/auth/entra/callback?code=c1&state={}", q("state"));
            let (s, loc, cookies) = get_raw(&app, &path, Some(&flow)).await;
            assert_eq!(s, StatusCode::FOUND);
            // Without this browser's flow cookie the answer is not accepted.
            let (_, other, _) = get_raw(&app, &path, None).await;
            assert_eq!(other, "/login?entra_error=expired");
            let session = cookies
                .into_iter()
                .find(|c| c.starts_with("ruptime_session=") && c.len() > "ruptime_session=".len());
            (loc, session)
        }
    };

    // Without the App Role: refused.
    let (loc, session) = sign_in("o1", "admin", json!(["Other.Role"])).await;
    assert_eq!(loc, "/login?entra_error=no_role");
    assert!(session.is_none());
    // Pre-provisioned: the local account named like the UPN binds and signs in.
    let (loc, session) = sign_in("o1", "ADMIN", json!(["Ruptime.Admin"])).await;
    assert_eq!(loc, "/dashboard");
    let (s, _, me) = call(&app, "GET", "/api/auth/me", session.as_deref(), None).await;
    assert_eq!(
        (s, me["username"].as_str()),
        (StatusCode::OK, Some("admin"))
    );
    let bound: Option<String> =
        sqlx::query_scalar("SELECT entra_oid FROM users WHERE username = 'admin'")
            .fetch_one(&state.db)
            .await
            .expect("row");
    assert_eq!(bound.as_deref(), Some("o1"));
    // Another identity cannot take over the bound name.
    let (loc, _) = sign_in("o2", "admin", json!(["Ruptime.Admin"])).await;
    assert_eq!(loc, "/login?entra_error=bound_other");
    // An empty object id would make every identity share one binding.
    let (loc, _) = sign_in("", "someone@example.com", json!(["Ruptime.Admin"])).await;
    assert_eq!(loc, "/login?entra_error=no_identity");
    // A local account with 2FA is never bound by name alone.
    sqlx::query("INSERT INTO users (username, password_hash, twofa_enabled) VALUES ('ops@example.com', 'x', TRUE)")
        .execute(&state.db)
        .await
        .expect("2fa user");
    let (loc, _) = sign_in("o9", "ops@example.com", json!(["Ruptime.Admin"])).await;
    assert_eq!(loc, "/login?entra_error=twofa");
    // Unknown user: refused unless automatic provisioning is on.
    let (loc, _) = sign_in("o3", "new@example.com", json!(["Ruptime.Admin"])).await;
    assert_eq!(loc, "/login?entra_error=no_account");
    ruptime_state::set_setting(&state.db, "entraAutoProvision", &json!(true))
        .await
        .expect("setting");
    let (loc, session) = sign_in("o3", "new@example.com", json!(["Ruptime.Admin"])).await;
    assert_eq!(loc, "/dashboard");
    let (_, _, me) = call(&app, "GET", "/api/auth/me", session.as_deref(), None).await;
    assert_eq!(me["username"], "new@example.com");
    // The created account has no local password.
    let (s, _, _) = call(
        &app,
        "POST",
        "/api/auth/login",
        None,
        Some(json!({"username": "new@example.com", "password": "!entra"})),
    )
    .await;
    assert_eq!(s, StatusCode::UNAUTHORIZED);
    // Without a password, a fresh Microsoft sign-in is the re-authentication for backups.
    let id: i64 = sqlx::query_scalar("SELECT id FROM users WHERE username = 'new@example.com'")
        .fetch_one(&state.db)
        .await
        .expect("user");
    let mut headers = axum::http::HeaderMap::new();
    headers.insert(
        header::COOKIE,
        session.clone().unwrap_or_default().parse().expect("cookie"),
    );
    // Entra users have no password, so the form sends none.
    let typed = String::new();
    let reauth = |h: axum::http::HeaderMap| {
        let db = state.db.clone();
        let typed = typed.clone();
        async move {
            ruptime_auth::reauthenticate(&db, id, &typed, &h)
                .await
                .expect("db")
        }
    };
    assert_eq!(reauth(headers.clone()).await, Ok(()));
    assert!(reauth(axum::http::HeaderMap::new()).await.is_err());
    sqlx::query(
        "UPDATE sessions SET created_at = now() - interval '11 minutes' WHERE user_id = $1",
    )
    .bind(id)
    .execute(&state.db)
    .await
    .expect("age session");
    assert!(
        reauth(headers).await.is_err(),
        "an old session is not a re-authentication"
    );
    // Microsoft's own refusal is shown.
    let (_, loc, cookies) = get_raw(&app, "/auth/entra/login", None).await;
    let url = reqwest::Url::parse(&loc).expect("url");
    let state_param = url
        .query_pairs()
        .find(|(n, _)| n == "state")
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default();
    let (_, loc, _) = get_raw(
        &app,
        &format!("/auth/entra/callback?state={state_param}&error=access_denied&error_description=User+cancelled"),
        cookies.first().map(String::as_str),
    )
    .await;
    assert_eq!(loc, "/login?entra_error=denied");
    ruptime_auth::test_hooks::set_entra(None, "", "", "");
}
