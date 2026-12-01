//! Authentication, sessions, 2FA, API keys and settings. OWNER: auth agent.
use std::net::SocketAddr;
use std::sync::LazyLock;

use argon2::Argon2;
use argon2::password_hash::{PasswordHasher, PasswordVerifier};
use axum::extract::{ConnectInfo, FromRequestParts, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use axum_extra::extract::CookieJar;
use base64::Engine;
use ruptime_core::{
    ApiError, AuthStatus, ChangePasswordRequest, LoginRequest, LoginResponse, Me, SetupRequest,
    TwoFaSetup,
};
use ruptime_state::AppState;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use sqlx::PgPool;

mod api_keys;
mod rate_limit;
mod settings;

pub use api_keys::verify_api_key;

const COOKIE: &str = "ruptime_session";
// better-auth defaults (upstream sets no session options): 7 days, or 1 day + browser-session cookie without remember-me.
const REMEMBER_SECS: i64 = 7 * 24 * 3600;
const SESSION_SECS: i64 = 24 * 3600;
const TOTP_ISSUER: &str = "ruptime";

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/auth/status", get(status))
        .route("/api/auth/setup", post(setup))
        .route("/api/auth/login", post(login))
        .route("/api/auth/logout", post(logout))
        .route("/api/auth/me", get(me))
        .route("/api/auth/password", post(change_password))
        .route("/api/auth/logout-others", post(logout_others))
        .route("/api/auth/2fa/prepare", post(twofa_prepare))
        .route("/api/auth/2fa/enable", post(twofa_enable))
        .route("/api/auth/2fa/disable", post(twofa_disable))
        .route("/api/auth/2fa/verify", post(twofa_verify))
        .route(
            "/api/settings",
            get(settings::get_settings).put(settings::put_settings),
        )
        .route("/api/api-keys", get(api_keys::list).post(api_keys::create))
        .route("/api/api-keys/{id}/enable", post(api_keys::enable))
        .route("/api/api-keys/{id}/disable", post(api_keys::disable))
        .route(
            "/api/api-keys/{id}",
            axum::routing::delete(api_keys::delete),
        )
}

/// Logged-in user. Rejects with 401 when there is no valid session (unless auth is disabled).
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub id: i64,
    pub username: String,
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = StatusCode;
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let internal = |e: sqlx::Error| {
            tracing::error!("auth lookup failed: {e}");
            StatusCode::INTERNAL_SERVER_ERROR
        };
        if let Some(hash) = session_hash(&parts.headers) {
            let row = sqlx::query_as::<_, (i64, String)>(
                "SELECT u.id, u.username FROM sessions s JOIN users u ON u.id = s.user_id \
                 WHERE s.token_hash = $1 AND s.expires_at > now() AND u.active",
            )
            .bind(hash)
            .fetch_optional(&state.db)
            .await
            .map_err(internal)?;
            if let Some((id, username)) = row {
                return Ok(AuthUser { id, username });
            }
        }
        if auth_disabled(&state.db).await.map_err(internal)? {
            let first = sqlx::query_as::<_, (i64, String)>(
                "SELECT id, username FROM users ORDER BY id LIMIT 1",
            )
            .fetch_optional(&state.db)
            .await
            .map_err(internal)?;
            if let Some((id, username)) = first {
                return Ok(AuthUser { id, username });
            }
        }
        Err(StatusCode::UNAUTHORIZED)
    }
}

// ---------- errors ----------

#[derive(Debug)]
pub(crate) struct Error(StatusCode, String);

pub(crate) type Result<T, E = Error> = std::result::Result<T, E>;

pub(crate) fn err(code: StatusCode, msg: impl Into<String>) -> Error {
    Error(code, msg.into())
}

impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        tracing::error!("database error: {e}");
        err(StatusCode::INTERNAL_SERVER_ERROR, "Internal server error")
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(ApiError { error: self.1 })).into_response()
    }
}

// ---------- helpers ----------

pub(crate) async fn auth_disabled(db: &PgPool) -> sqlx::Result<bool> {
    Ok(ruptime_state::get_setting(db, "disableAuth").await? == Some(Value::Bool(true)))
}

fn sha256_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn session_hash(headers: &HeaderMap) -> Option<String> {
    CookieJar::from_headers(headers)
        .get(COOKIE)
        .map(|c| sha256_hex(c.value()))
}

pub(crate) fn random_token() -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(rand::random::<[u8; 32]>())
}

pub(crate) async fn hash_secret(secret: String) -> Result<String> {
    tokio::task::spawn_blocking(move || {
        Argon2::default()
            .hash_password(secret.as_bytes())
            .map(|h| h.to_string())
    })
    .await
    .map_err(|e| {
        err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("hashing failed: {e}"),
        )
    })?
    .map_err(|e| {
        err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("hashing failed: {e}"),
        )
    })
}

/// A real hash to verify against when the user/key does not exist, so timing does not reveal it.
static DUMMY_HASH: LazyLock<String> = LazyLock::new(|| {
    Argon2::default()
        .hash_password(b"ruptime-dummy-password")
        .map(|h| h.to_string())
        .unwrap_or_default()
});

/// Argon2 verify (constant-time compare inside). `hash = None` burns the same time and returns false.
pub(crate) async fn verify_secret(secret: String, hash: Option<String>) -> bool {
    tokio::task::spawn_blocking(move || {
        let ok_hash = hash.is_some();
        let hash = hash.unwrap_or_else(|| DUMMY_HASH.clone());
        Argon2::default()
            .verify_password(secret.as_bytes(), hash.as_str())
            .is_ok()
            && ok_hash
    })
    .await
    .unwrap_or(false)
}

pub(crate) async fn check_password(db: &PgPool, user_id: i64, password: &str) -> Result<()> {
    let hash = sqlx::query_scalar::<_, String>("SELECT password_hash FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(db)
        .await?;
    if verify_secret(password.to_string(), hash).await {
        Ok(())
    } else {
        Err(err(StatusCode::BAD_REQUEST, "Incorrect current password"))
    }
}

/// better-auth emailAndPassword defaults: 8..=128 characters.
fn validate_password(p: &str) -> Result<()> {
    match p.chars().count() {
        n if n < 8 => Err(err(StatusCode::BAD_REQUEST, "Password too short")),
        n if n > 128 => Err(err(StatusCode::BAD_REQUEST, "Password too long")),
        _ => Ok(()),
    }
}

/// Client IP for rate limiting: the last X-Forwarded-For hop (added by the trusted proxy, GHSA-gr3j-4pc8-v9q7)
/// only when `trustProxy` is on, else the socket address.
struct ClientIp(String);

impl FromRequestParts<AppState> for ClientIp {
    type Rejection = Error;
    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        if settings::trust_proxy(&state.db).await?
            && let Some(ip) = parts
                .headers
                .get_all("x-forwarded-for")
                .iter()
                .next_back()
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.rsplit(',').next())
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            return Ok(ClientIp(ip.to_string()));
        }
        // Without ConnectInfo (e.g. in tests) all clients share one bucket.
        let ip = parts
            .extensions
            .get::<ConnectInfo<SocketAddr>>()
            .map(|c| c.0.ip().to_string());
        Ok(ClientIp(ip.unwrap_or_else(|| "unknown".into())))
    }
}

async fn load_me(db: &PgPool, id: i64) -> Result<Me> {
    let (id, username, twofa_enabled, timezone) =
        sqlx::query_as::<_, (i64, String, bool, Option<String>)>(
            "SELECT id, username, twofa_enabled, timezone FROM users WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| err(StatusCode::UNAUTHORIZED, "Unauthorized"))?;
    Ok(Me {
        id,
        username,
        twofa_enabled,
        timezone,
    })
}

fn cookie_header(state: &AppState, value: &str, max_age: Option<i64>) -> Result<HeaderValue> {
    let mut c = format!("{COOKIE}={value}; HttpOnly; SameSite=Lax; Path=/");
    if let Some(s) = max_age {
        c.push_str(&format!("; Max-Age={s}"));
    }
    if state.config.cookie_secure {
        c.push_str("; Secure");
    }
    HeaderValue::from_str(&c).map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "invalid cookie"))
}

/// Creates a session row and returns the Set-Cookie value.
async fn create_session(
    state: &AppState,
    user_id: i64,
    remember: bool,
    headers: &HeaderMap,
    ip: &str,
) -> Result<HeaderValue> {
    let token = random_token();
    let secs = if remember {
        REMEMBER_SECS
    } else {
        SESSION_SECS
    };
    let ua = headers
        .get(header::USER_AGENT)
        .and_then(|v| v.to_str().ok());
    sqlx::query("DELETE FROM sessions WHERE expires_at < now()")
        .execute(&state.db)
        .await?;
    sqlx::query(
        "INSERT INTO sessions (token_hash, user_id, expires_at, user_agent, ip) \
         VALUES ($1, $2, now() + make_interval(secs => $3), $4, $5)",
    )
    .bind(sha256_hex(&token))
    .bind(user_id)
    .bind(secs as f64)
    .bind(ua)
    .bind(ip)
    .execute(&state.db)
    .await?;
    cookie_header(state, &token, remember.then_some(secs))
}

// ---------- TOTP ----------

fn totp(secret_b32: &str, account: Option<&str>) -> Result<totp_rs::Totp> {
    let secret = totp_rs::Secret::try_from_base32(secret_b32)
        .map_err(|_| err(StatusCode::INTERNAL_SERVER_ERROR, "invalid 2FA secret"))?;
    let mut b = totp_rs::Builder::new().with_secret(secret);
    if let Some(a) = account {
        // totp-rs rejects ':' in labels; the label only affects how authenticator apps display it.
        b = b
            .with_account_name(a.replace(':', "_"))
            .with_issuer(Some(TOTP_ISSUER));
    }
    b.build()
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, format!("2FA error: {e}")))
}

/// Valid code (±1 step, like upstream notp window 1) that is not the last one used for login.
fn token_ok(secret: &str, last: Option<&str>, token: &str) -> Result<bool> {
    let token = token.trim();
    let now = chrono::Utc::now().timestamp().max(0) as u64;
    Ok(last != Some(token) && totp(secret, None)?.check(token, now).is_some())
}

#[derive(sqlx::FromRow)]
struct TwoFa {
    twofa_secret: Option<String>,
    twofa_enabled: bool,
    twofa_last_token: Option<String>,
}

async fn load_twofa(db: &PgPool, id: i64) -> Result<TwoFa> {
    Ok(sqlx::query_as::<_, TwoFa>(
        "SELECT twofa_secret, twofa_enabled, twofa_last_token FROM users WHERE id = $1",
    )
    .bind(id)
    .fetch_one(db)
    .await?)
}

// ---------- handlers ----------

async fn status(
    State(state): State<AppState>,
    user: Result<AuthUser, StatusCode>,
) -> Result<Json<AuthStatus>> {
    let users: i64 = sqlx::query_scalar("SELECT count(*) FROM users")
        .fetch_one(&state.db)
        .await?;
    let me = match user {
        Ok(u) => Some(load_me(&state.db, u.id).await?),
        Err(StatusCode::UNAUTHORIZED) => None,
        Err(_) => {
            return Err(err(
                StatusCode::INTERNAL_SERVER_ERROR,
                "Internal server error",
            ));
        }
    };
    Ok(Json(AuthStatus {
        setup_required: users == 0,
        logged_in: me.is_some(),
        me,
    }))
}

async fn setup(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<SetupRequest>,
) -> Result<Response> {
    let username = req.username.trim();
    if username.is_empty() || username.chars().count() > 255 {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid username"));
    }
    validate_password(&req.password)?;
    let hash = hash_secret(req.password).await?;

    let mut tx = state.db.begin().await?;
    // Serializes concurrent setups (upstream: processingSetup flag).
    sqlx::query("LOCK TABLE users IN EXCLUSIVE MODE")
        .execute(&mut *tx)
        .await?;
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users)")
        .fetch_one(&mut *tx)
        .await?;
    if exists {
        return Err(err(
            StatusCode::CONFLICT,
            "ruptime has been initialized. If you want to run setup again, please delete the database.",
        ));
    }
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO users (username, password_hash) VALUES ($1, $2) RETURNING id",
    )
    .bind(username)
    .bind(hash)
    .fetch_one(&mut *tx)
    .await?;
    tx.commit().await?;

    let cookie = create_session(&state, id, false, &headers, &ip).await?;
    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(load_me(&state.db, id).await?),
    )
        .into_response())
}

async fn login(
    State(state): State<AppState>,
    ClientIp(ip): ClientIp,
    headers: HeaderMap,
    Json(req): Json<LoginRequest>,
) -> Result<Response> {
    if !rate_limit::login_pass(&ip) {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, rate_limit::MESSAGE));
    }

    #[derive(sqlx::FromRow)]
    struct Row {
        id: i64,
        password_hash: String,
        twofa_secret: Option<String>,
        twofa_enabled: bool,
        twofa_last_token: Option<String>,
    }
    let row = sqlx::query_as::<_, Row>(
        "SELECT id, password_hash, twofa_secret, twofa_enabled, twofa_last_token FROM users \
         WHERE TRIM(username) = $1 AND active ORDER BY id LIMIT 1",
    )
    .bind(req.username.trim())
    .fetch_optional(&state.db)
    .await?;
    let ok = verify_secret(req.password, row.as_ref().map(|r| r.password_hash.clone())).await;
    let Some(user) = row.filter(|_| ok) else {
        tracing::warn!(
            "Incorrect username or password for user {:?} from {ip}",
            req.username
        );
        return Err(err(
            StatusCode::UNAUTHORIZED,
            "Incorrect username or password.",
        ));
    };

    if user.twofa_enabled {
        let Some(token) = req
            .token
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        else {
            return Ok(Json(LoginResponse::TwoFactorRequired).into_response());
        };
        let secret = user.twofa_secret.as_deref().unwrap_or_default();
        let valid = token_ok(secret, user.twofa_last_token.as_deref(), token)?
            // Consume atomically so two concurrent logins cannot reuse one code.
            && sqlx::query("UPDATE users SET twofa_last_token = $1 WHERE id = $2 AND twofa_last_token IS DISTINCT FROM $1")
                .bind(token)
                .bind(user.id)
                .execute(&state.db)
                .await?
                .rows_affected()
                == 1;
        if !valid {
            return Err(err(StatusCode::UNAUTHORIZED, "Invalid Token!"));
        }
    }

    let cookie = create_session(&state, user.id, req.remember, &headers, &ip).await?;
    let me = load_me(&state.db, user.id).await?;
    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(LoginResponse::Ok { me }),
    )
        .into_response())
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<Response> {
    if let Some(hash) = session_hash(&headers) {
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
            .bind(hash)
            .execute(&state.db)
            .await?;
    }
    let cookie = cookie_header(&state, "", Some(0))?;
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

async fn me(State(state): State<AppState>, user: AuthUser) -> Result<Json<Me>> {
    Ok(Json(load_me(&state.db, user.id).await?))
}

async fn revoke_other_sessions(db: &PgPool, user_id: i64, headers: &HeaderMap) -> Result<()> {
    sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND token_hash IS DISTINCT FROM $2")
        .bind(user_id)
        .bind(session_hash(headers))
        .execute(db)
        .await?;
    Ok(())
}

async fn change_password(
    State(state): State<AppState>,
    user: AuthUser,
    headers: HeaderMap,
    Json(req): Json<ChangePasswordRequest>,
) -> Result<StatusCode> {
    check_password(&state.db, user.id, &req.current_password).await?;
    validate_password(&req.new_password)?;
    let hash = hash_secret(req.new_password).await?;
    sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
        .bind(hash)
        .bind(user.id)
        .execute(&state.db)
        .await?;
    revoke_other_sessions(&state.db, user.id, &headers).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn logout_others(
    State(state): State<AppState>,
    user: AuthUser,
    headers: HeaderMap,
) -> Result<StatusCode> {
    revoke_other_sessions(&state.db, user.id, &headers).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct PasswordBody {
    password: String,
}

#[derive(Deserialize)]
struct PasswordTokenBody {
    password: String,
    token: String,
}

#[derive(Deserialize)]
struct TokenBody {
    token: String,
}

async fn twofa_prepare(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<PasswordBody>,
) -> Result<Json<TwoFaSetup>> {
    check_password(&state.db, user.id, &body.password).await?;
    if load_twofa(&state.db, user.id).await?.twofa_enabled {
        return Err(err(StatusCode::BAD_REQUEST, "2FA is already enabled."));
    }
    let secret = totp_rs::Secret::generate().to_base32();
    let uri = totp(&secret, Some(&user.username))?
        .to_url()
        .map_err(|e| err(StatusCode::INTERNAL_SERVER_ERROR, format!("2FA error: {e}")))?;
    sqlx::query("UPDATE users SET twofa_secret = $1 WHERE id = $2")
        .bind(&secret)
        .bind(user.id)
        .execute(&state.db)
        .await?;
    Ok(Json(TwoFaSetup { secret, uri }))
}

/// Password + current code against the stored secret.
async fn check_password_and_token(
    db: &PgPool,
    user_id: i64,
    body: &PasswordTokenBody,
) -> Result<TwoFa> {
    check_password(db, user_id, &body.password).await?;
    let t = load_twofa(db, user_id).await?;
    let Some(secret) = t.twofa_secret.as_deref() else {
        return Err(err(StatusCode::BAD_REQUEST, "2FA is not prepared."));
    };
    if !token_ok(secret, t.twofa_last_token.as_deref(), &body.token)? {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid Token!"));
    }
    Ok(t)
}

async fn twofa_enable(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<PasswordTokenBody>,
) -> Result<StatusCode> {
    if check_password_and_token(&state.db, user.id, &body)
        .await?
        .twofa_enabled
    {
        return Err(err(StatusCode::BAD_REQUEST, "2FA is already enabled."));
    }
    sqlx::query("UPDATE users SET twofa_enabled = TRUE WHERE id = $1")
        .bind(user.id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn twofa_disable(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<PasswordTokenBody>,
) -> Result<StatusCode> {
    check_password_and_token(&state.db, user.id, &body).await?;
    sqlx::query("UPDATE users SET twofa_enabled = FALSE, twofa_secret = NULL, twofa_last_token = NULL WHERE id = $1")
        .bind(user.id)
        .execute(&state.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn twofa_verify(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<TokenBody>,
) -> Result<Json<Value>> {
    let t = load_twofa(&state.db, user.id).await?;
    let valid = match t.twofa_secret.as_deref() {
        Some(secret) => token_ok(secret, t.twofa_last_token.as_deref(), &body.token)?,
        None => false,
    };
    Ok(Json(json!({ "valid": valid })))
}
