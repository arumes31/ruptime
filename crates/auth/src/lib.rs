//! Authentication, sessions, 2FA, API keys and settings. OWNER: auth agent.
use std::net::SocketAddr;
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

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
pub mod audit;
mod entra;
mod leak_check;
mod rate_limit;
mod settings;
pub mod update_check;

pub use api_keys::{
    BETTER_AUTH_KEY_PREFIX, KeyAuth, SCOPES, better_auth_key_hash, verify_api_key, verify_key,
};
pub use rate_limit::{
    MESSAGE as RATE_LIMIT_MESSAGE, api_ip_pass, api_key_failed, api_pass, client as limit_key,
    docs_pass,
};

/// Switches for integration tests (the leak-check mock and the setup window). Not part of the API.
#[doc(hidden)]
pub mod test_hooks {
    /// `None` restores the real Have I Been Pwned range URL.
    pub fn set_leak_check_url(url: Option<String>) {
        crate::leak_check::set_base(url);
    }
    /// Creates an active API key for the user and returns its `uk<id>_<secret>` form.
    pub async fn create_api_key(db: &sqlx::PgPool, user_id: i64) -> anyhow::Result<String> {
        let secret = crate::random_token();
        let hash = crate::hash_secret(secret.clone())
            .await
            .map_err(|e| anyhow::anyhow!(e.1))?;
        let id: i64 = sqlx::query_scalar(
            "INSERT INTO api_keys (user_id, name, key_hash, active) VALUES ($1, 'test', $2, TRUE) RETURNING id",
        )
        .bind(user_id)
        .bind(hash)
        .fetch_one(db)
        .await?;
        Ok(format!("uk{id}_{secret}"))
    }
    /// Entra sign-in configuration for tests; `None` returns to the environment.
    pub fn set_entra(authority: Option<&str>, tenant: &str, client: &str, admin_role: &str) {
        crate::entra::set_override(authority.map(|a| crate::entra::Config {
            tenant: tenant.into(),
            client: client.into(),
            secret: "test-secret".into(),
            redirect: "http://localhost/auth/entra/callback".into(),
            scopes: "openid profile email".into(),
            admin_role: admin_role.into(),
            authority: a.into(),
        }));
    }
    /// Sets the setup window and forgets when setup was first offered.
    pub fn set_setup_window(window: std::time::Duration) {
        if let Ok(mut s) = crate::SETUP.lock() {
            *s = (window, None);
        }
    }
}

const COOKIE: &str = "ruptime_session";
// better-auth defaults (upstream sets no session options): 7 days, or 1 day + browser-session cookie without remember-me.
const REMEMBER_SECS: i64 = 7 * 24 * 3600;
const SESSION_SECS: i64 = 24 * 3600;
const TOTP_ISSUER: &str = "ruptime";
const SETUP_EXPIRED: &str = "Setup has expired. Please restart the server";

/// (window, when the clock started). Upstream starts it when `/api/auth/status` first offers setup;
/// here it starts with the server (see `router`), so an untouched install is not claimable for ever.
/// Setup stays closed until the server restarts.
static SETUP: Mutex<(Duration, Option<Instant>)> = Mutex::new((Duration::from_secs(600), None));

/// `offer` starts the clock on first use. True once the window has passed.
fn setup_expired(offer: bool) -> bool {
    let Ok(mut s) = SETUP.lock() else {
        return true;
    };
    if offer && s.1.is_none() {
        s.1 = Some(Instant::now());
    }
    s.1.is_some_and(|t| t.elapsed() >= s.0)
}

pub fn router() -> Router<AppState> {
    // Starts the setup window with the server.
    let _ = setup_expired(true);
    Router::new()
        .route("/api/auth/status", get(status))
        .route("/api/auth/setup", post(setup))
        .route("/api/auth/login", post(login))
        .route("/api/auth/logout", post(logout))
        .route("/api/auth/me", get(me))
        .route("/api/auth/password", post(change_password))
        .route("/api/auth/logout-others", post(logout_others))
        .route("/api/auth/sessions", get(sessions))
        .route(
            "/api/auth/sessions/{id}",
            axum::routing::delete(delete_session),
        )
        .route("/api/audit-log", get(audit::list))
        .route("/auth/entra/login", get(entra::login))
        .route("/auth/entra/callback", get(entra::callback))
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
        if cross_origin_write(parts) {
            return Err(StatusCode::FORBIDDEN);
        }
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

/// CSRF guard for the ambient credentials this extractor accepts (session cookie, disabled auth):
/// a state-changing request the browser marks as not same-origin is refused. SameSite=Lax alone
/// lets sibling subdomains (same site) post. Non-browser clients send no `Sec-Fetch-Site`.
fn cross_origin_write(parts: &Parts) -> bool {
    !matches!(
        parts.method,
        axum::http::Method::GET | axum::http::Method::HEAD | axum::http::Method::OPTIONS
    ) && cross_site(&parts.headers)
}

/// The browser says the request came from another site or a sibling subdomain.
fn cross_site(headers: &HeaderMap) -> bool {
    headers
        .get("sec-fetch-site")
        .is_some_and(|v| !matches!(v.as_bytes(), b"same-origin" | b"none"))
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

/// Whether the request carries a session cookie (valid or not).
pub fn has_session_cookie(headers: &HeaderMap) -> bool {
    CookieJar::from_headers(headers).get(COOKIE).is_some()
}

/// Upstream doubleCheckPassword: the password of the user owning the request's session.
pub async fn double_check_password(
    db: &PgPool,
    headers: &HeaderMap,
    password: &str,
) -> anyhow::Result<std::result::Result<(), String>> {
    let id = match session_hash(headers) {
        Some(hash) => {
            sqlx::query_scalar::<_, i64>(
                "SELECT user_id FROM sessions WHERE token_hash = $1 AND expires_at > now()",
            )
            .bind(hash)
            .fetch_optional(db)
            .await?
        }
        None => None,
    };
    let Some(id) = id else {
        return Ok(Err("Incorrect current password".into()));
    };
    Ok(match check_password(db, id, password).await {
        Ok(()) => Ok(()),
        Err(e) if matches!(e.0, StatusCode::BAD_REQUEST | StatusCode::TOO_MANY_REQUESTS) => {
            Err(e.1)
        }
        Err(e) => anyhow::bail!(e.1),
    })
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

/// Password/secret verify (constant-time compares inside). Argon2, plus the formats an imported upstream
/// database holds: npm password-hash SHA-1 and bcrypt (server/password-hash.js), better-auth's scrypt `salt:key`.
/// `hash = None` burns the same time as argon2 and returns false.
pub(crate) async fn verify_secret(secret: String, hash: Option<String>) -> bool {
    tokio::task::spawn_blocking(move || {
        let ok_hash = hash.is_some();
        let hash = hash.unwrap_or_else(|| DUMMY_HASH.clone());
        verify_hash(&secret, &hash) && ok_hash
    })
    .await
    .unwrap_or(false)
}

fn verify_hash(secret: &str, hash: &str) -> bool {
    if hash.starts_with("sha1") {
        return verify_password_hash_sha1(secret, hash);
    }
    if ["$2a$", "$2b$", "$2y$"].iter().any(|p| hash.starts_with(p)) {
        return bcrypt::verify(secret, hash).unwrap_or(false);
    }
    if let Some((salt, key)) = hash.split_once(':')
        && !hash.starts_with('$')
    {
        return verify_better_auth_scrypt(secret, salt, key);
    }
    Argon2::default()
        .verify_password(secret.as_bytes(), hash)
        .is_ok()
}

/// npm `password-hash` 1.2 (upstream v1 hashes, server/password-hash.js isSHA1): `sha1$salt$iterations$hex`
/// or `sha1$salt$hex` (1 iteration); each round is hex(HMAC-SHA1(key = salt, message = previous round)).
fn verify_password_hash_sha1(secret: &str, hash: &str) -> bool {
    use hmac::{KeyInit, Mac};
    let parts: Vec<&str> = hash.split('$').collect();
    let (salt, iterations, expected) = match parts.as_slice() {
        ["sha1", salt, digest] => (*salt, 1, *digest),
        ["sha1", salt, iterations, digest] => match iterations.parse::<u32>() {
            // The cap only guards against a corrupt row burning CPU.
            Ok(n @ 1..=100_000) => (*salt, n, *digest),
            _ => return false,
        },
        _ => return false,
    };
    if secret.is_empty() {
        return false;
    }
    let mut current = secret.to_string();
    for _ in 0..iterations {
        let Ok(mut mac) = hmac::Hmac::<sha1::Sha1>::new_from_slice(salt.as_bytes()) else {
            return false;
        };
        mac.update(current.as_bytes());
        current = mac
            .finalize()
            .into_bytes()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
    }
    ct_eq(&current, expected)
}

/// Constant-time string compare.
fn ct_eq(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0u8, |acc, (x, y)| acc | (x ^ y))
            == 0
}

/// @better-auth/utils 0.5 password.node: scrypt(NFKC(password), salt as its hex text, N=16384, r=16, p=1, 64 bytes).
fn verify_better_auth_scrypt(secret: &str, salt: &str, key_hex: &str) -> bool {
    use unicode_normalization::UnicodeNormalization;
    let Ok(params) = scrypt::Params::new(14, 16, 1) else {
        return false;
    };
    let password: String = secret.nfkc().collect();
    let mut out = [0u8; 64];
    if scrypt::scrypt(password.as_bytes(), salt.as_bytes(), &params, &mut out).is_err() {
        return false;
    }
    let hex: String = out.iter().map(|b| format!("{b:02x}")).collect();
    ct_eq(&hex, key_hex)
}

/// After a successful login: an imported upstream hash (SHA-1 / bcrypt / scrypt) is replaced by argon2.
/// Opportunistic: a failure is logged and the login goes on.
async fn upgrade_hash(db: &PgPool, user_id: i64, password: &str, hash: &str) {
    if hash.starts_with("$argon2") {
        return;
    }
    let new = match hash_secret(password.to_string()).await {
        Ok(h) => h,
        Err(e) => {
            tracing::warn!("password rehash failed for user {user_id}: {}", e.1);
            return;
        }
    };
    let res =
        sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2 AND password_hash = $3")
            .bind(new)
            .bind(user_id)
            .bind(hash)
            .execute(db)
            .await;
    match res {
        Ok(_) => tracing::info!("upgraded the password hash of user {user_id} to argon2"),
        Err(e) => tracing::warn!("password rehash failed for user {user_id}: {e}"),
    }
}

/// Password and 2FA re-checks of a signed-in user share the login limit, so a stolen session
/// cannot guess the password or a code without end.
fn reauth_pass(user_id: i64) -> bool {
    rate_limit::login_pass(&format!("reauth:{user_id}"))
}

pub(crate) async fn check_password(db: &PgPool, user_id: i64, password: &str) -> Result<()> {
    if !reauth_pass(user_id) {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, rate_limit::MESSAGE));
    }
    if stored_password_matches(db, user_id, password).await? {
        Ok(())
    } else {
        Err(err(StatusCode::BAD_REQUEST, "Incorrect current password"))
    }
}

/// Whether `password` is user `user_id`'s current password (re-authentication before sensitive actions).
pub async fn password_matches(db: &PgPool, user_id: i64, password: &str) -> sqlx::Result<bool> {
    Ok(reauth_pass(user_id) && stored_password_matches(db, user_id, password).await?)
}

async fn stored_password_matches(db: &PgPool, user_id: i64, password: &str) -> sqlx::Result<bool> {
    let hash = sqlx::query_scalar::<_, String>("SELECT password_hash FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(db)
        .await?;
    Ok(verify_secret(password.to_string(), hash).await)
}

/// Re-authentication for sensitive actions (backups): the password, or for an account that signs in
/// only with Microsoft Entra ID (no local password) a current session started in the last 10
/// minutes. `Err` holds the message to show.
pub async fn reauthenticate(
    db: &PgPool,
    user_id: i64,
    password: &str,
    headers: &HeaderMap,
) -> sqlx::Result<std::result::Result<(), &'static str>> {
    let hash = sqlx::query_scalar::<_, String>("SELECT password_hash FROM users WHERE id = $1")
        .bind(user_id)
        .fetch_optional(db)
        .await?;
    if hash.as_deref() == Some(entra::NO_PASSWORD) {
        let fresh =
            match session_hash(headers) {
                Some(token) => sqlx::query_scalar::<_, bool>(
                    "SELECT EXISTS (SELECT 1 FROM sessions WHERE token_hash = $1 AND user_id = $2 \
                 AND expires_at > now() AND created_at > now() - interval '10 minutes')",
                )
                .bind(token)
                .bind(user_id)
                .fetch_one(db)
                .await?,
                None => false,
            };
        return Ok(if fresh {
            Ok(())
        } else {
            Err("Sign in with Microsoft again, then retry within 10 minutes.")
        });
    }
    if !reauth_pass(user_id) {
        return Ok(Err(rate_limit::MESSAGE));
    }
    Ok(if verify_secret(password.to_string(), hash).await {
        Ok(())
    } else {
        Err("Incorrect current password")
    })
}

/// Username + password check against the active user (for /metrics basic auth). Users with 2FA never
/// pass: a password alone must not unlock an account that needs a second factor (use an API key).
/// Unknown users burn the same argon2 time. Rate limiting is the caller's job.
pub async fn verify_password(db: &PgPool, username: &str, password: &str) -> anyhow::Result<bool> {
    let hash = sqlx::query_scalar::<_, String>(
        "SELECT password_hash FROM users WHERE TRIM(username) = $1 AND active AND NOT twofa_enabled ORDER BY id LIMIT 1",
    )
    .bind(username.trim())
    .fetch_optional(db)
    .await?;
    Ok(verify_secret(password.to_string(), hash).await)
}

/// The named user, or the first one (upstream extra/reset-password.js picks the first user).
async fn cli_user(db: &PgPool, username: Option<&str>) -> anyhow::Result<(i64, String)> {
    let row = match username {
        Some(u) => {
            sqlx::query_as::<_, (i64, String)>(
                "SELECT id, username FROM users WHERE TRIM(username) = $1 ORDER BY id LIMIT 1",
            )
            .bind(u.trim())
            .fetch_optional(db)
            .await?
        }
        None => {
            sqlx::query_as("SELECT id, username FROM users ORDER BY id LIMIT 1")
                .fetch_optional(db)
                .await?
        }
    };
    row.ok_or_else(|| match username {
        Some(u) => anyhow::anyhow!("User {u:?} not found."),
        None => anyhow::anyhow!("No user found, have you installed ruptime?"),
    })
}

/// CLI `reset-password`: sets the password and revokes every session of the user. Returns the username.
pub async fn reset_password(
    db: &PgPool,
    username: Option<&str>,
    new_password: &str,
) -> anyhow::Result<String> {
    let (id, name) = cli_user(db, username).await?;
    validate_password(new_password).map_err(|e| anyhow::anyhow!(e.1))?;
    let hash = hash_secret(new_password.to_string())
        .await
        .map_err(|e| anyhow::anyhow!(e.1))?;
    let mut tx = db.begin().await?;
    sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
        .bind(hash)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    sqlx::query("DELETE FROM sessions WHERE user_id = $1")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(name)
}

/// CLI `remove-2fa` (upstream extra/remove-2fa.js). Returns the username.
pub async fn remove_2fa(db: &PgPool, username: Option<&str>) -> anyhow::Result<String> {
    let (id, name) = cli_user(db, username).await?;
    sqlx::query("UPDATE users SET twofa_enabled = FALSE, twofa_secret = NULL, twofa_last_token = NULL WHERE id = $1")
        .bind(id)
        .execute(db)
        .await?;
    Ok(name)
}

/// Creates the admin from env `RUPTIME_INITIAL_ADMIN_USERNAME` / `RUPTIME_INITIAL_ADMIN_PASSWORD` when no
/// user exists yet. Does nothing when either variable is missing.
pub async fn ensure_initial_admin(db: &PgPool) -> anyhow::Result<()> {
    let var = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
    let (Some(username), Some(password)) = (
        var("RUPTIME_INITIAL_ADMIN_USERNAME"),
        var("RUPTIME_INITIAL_ADMIN_PASSWORD"),
    ) else {
        return Ok(());
    };
    create_initial_admin(db, username.trim(), &password).await
}

async fn create_initial_admin(db: &PgPool, username: &str, password: &str) -> anyhow::Result<()> {
    validate_password(password).map_err(|e| anyhow::anyhow!("initial admin: {}", e.1))?;
    let hash = hash_secret(password.to_string())
        .await
        .map_err(|e| anyhow::anyhow!(e.1))?;
    // The WHERE clause keeps this a no-op once any user exists.
    let n = sqlx::query(
        "INSERT INTO users (username, password_hash) SELECT $1, $2 WHERE NOT EXISTS (SELECT 1 FROM users)",
    )
    .bind(username)
    .bind(hash)
    .execute(db)
    .await?
    .rows_affected();
    if n == 1 {
        tracing::info!("created initial admin user {username:?}");
    }
    Ok(())
}

async fn reject_leaked(state: &AppState, password: &str) -> Result<()> {
    if leak_check::is_leaked(&state.http, password).await {
        return Err(err(StatusCode::BAD_REQUEST, leak_check::MESSAGE));
    }
    Ok(())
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

/// The client IP used for rate limiting (see `ClientIp`); "unknown" when the trustProxy lookup fails.
pub async fn client_ip(state: &AppState, parts: &mut Parts) -> String {
    ClientIp::from_request_parts(parts, state)
        .await
        .map_or_else(|_| "unknown".into(), |c| c.0)
}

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

/// Upstream util.ts shouldSecureCookies: forced by config, an https Origin/Referer, or the proxy's
/// X-Forwarded-Proto (only when `trustProxy` is on — otherwise the client controls that header).
async fn secure_request(state: &AppState, headers: &HeaderMap) -> Result<bool> {
    if state.config.cookie_secure {
        return Ok(true);
    }
    let get = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    if let Some(origin) = get("origin").or_else(|| get("referer")) {
        return Ok(origin.starts_with("https://"));
    }
    Ok(get("x-forwarded-proto")
        .is_some_and(|p| p.split(',').next().map(str::trim) == Some("https"))
        && settings::trust_proxy(&state.db).await?)
}

fn cookie_header(secure: bool, value: &str, max_age: Option<i64>) -> Result<HeaderValue> {
    let mut c = format!("{COOKIE}={value}; HttpOnly; SameSite=Lax; Path=/");
    if let Some(s) = max_age {
        c.push_str(&format!("; Max-Age={s}"));
    }
    if secure {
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
    cookie_header(
        secure_request(state, headers).await?,
        &token,
        remember.then_some(secs),
    )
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
        // Upstream needSetup: false once the window has passed.
        setup_required: users == 0 && !setup_expired(true),
        logged_in: me.is_some(),
        me,
        entra_enabled: entra::config().is_some(),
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
    if setup_expired(false) {
        tracing::error!("{SETUP_EXPIRED}");
        return Err(err(StatusCode::FORBIDDEN, SETUP_EXPIRED));
    }
    if !rate_limit::login_pass(&ip) {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, rate_limit::MESSAGE));
    }
    const INITIALIZED: &str =
        "ruptime has been initialized. If you want to run setup again, please delete the database.";
    // Cheap answer for initialized instances before the leak check and hashing (rechecked under the lock).
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM users)")
        .fetch_one(&state.db)
        .await?;
    if exists {
        return Err(err(StatusCode::CONFLICT, INITIALIZED));
    }
    validate_password(&req.password)?;
    reject_leaked(&state, &req.password).await?;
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
        return Err(err(StatusCode::CONFLICT, INITIALIZED));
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
    if rate_limit::login_locked(&req.username, &ip) {
        return Err(err(
            StatusCode::TOO_MANY_REQUESTS,
            "Too many failed logins for this account, try again in 15 minutes.",
        ));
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
    let ok = verify_secret(
        req.password.clone(),
        row.as_ref().map(|r| r.password_hash.clone()),
    )
    .await;
    let Some(user) = row.filter(|_| ok) else {
        tracing::warn!(
            "Incorrect username or password for user {:?} from {ip}",
            req.username
        );
        rate_limit::login_failed(&req.username, &ip);
        audit::record(
            &state.db,
            None,
            req.username.trim(),
            "login.failed",
            "",
            json!({}),
            Some(&ip),
        )
        .await;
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
            rate_limit::login_failed(&req.username, &ip);
            audit::record(
                &state.db,
                Some(user.id),
                req.username.trim(),
                "login.failed",
                "",
                json!({"reason": "2fa"}),
                Some(&ip),
            )
            .await;
            return Err(err(StatusCode::UNAUTHORIZED, "Invalid Token!"));
        }
    }
    // Only once every factor passed.
    upgrade_hash(&state.db, user.id, &req.password, &user.password_hash).await;
    rate_limit::login_succeeded(&req.username, &ip);
    audit::record(
        &state.db,
        Some(user.id),
        req.username.trim(),
        "login",
        "",
        json!({}),
        Some(&ip),
    )
    .await;

    let cookie = create_session(&state, user.id, req.remember, &headers, &ip).await?;
    let me = load_me(&state.db, user.id).await?;
    Ok((
        [(header::SET_COOKIE, cookie)],
        Json(LoginResponse::Ok { me }),
    )
        .into_response())
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Result<Response> {
    if cross_site(&headers) {
        return Err(err(StatusCode::FORBIDDEN, "Cross-site request refused"));
    }
    if let Some(hash) = session_hash(&headers) {
        sqlx::query("DELETE FROM sessions WHERE token_hash = $1")
            .bind(hash)
            .execute(&state.db)
            .await?;
    }
    let cookie = cookie_header(secure_request(&state, &headers).await?, "", Some(0))?;
    Ok((StatusCode::NO_CONTENT, [(header::SET_COOKIE, cookie)]).into_response())
}

async fn me(State(state): State<AppState>, user: AuthUser) -> Result<Json<Me>> {
    Ok(Json(load_me(&state.db, user.id).await?))
}

async fn revoke_other_sessions(
    db: impl sqlx::PgExecutor<'_>,
    user_id: i64,
    headers: &HeaderMap,
) -> Result<()> {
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
    reject_leaked(&state, &req.new_password).await?;
    let hash = hash_secret(req.new_password).await?;
    // One transaction: other sessions never outlive the old password.
    let mut tx = state.db.begin().await?;
    sqlx::query("UPDATE users SET password_hash = $1 WHERE id = $2")
        .bind(hash)
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    revoke_other_sessions(&mut *tx, user.id, &headers).await?;
    tx.commit().await?;
    audit::record(
        &state.db,
        Some(user.id),
        &user.username,
        "password.change",
        "",
        json!({}),
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn logout_others(
    State(state): State<AppState>,
    user: AuthUser,
    headers: HeaderMap,
) -> Result<StatusCode> {
    revoke_other_sessions(&state.db, user.id, &headers).await?;
    audit::record(
        &state.db,
        Some(user.id),
        &user.username,
        "sessions.revoke_others",
        "",
        json!({}),
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

/// Public id of a session: the start of its token hash (enough to tell sessions apart, useless as a cookie).
fn session_id(token_hash: &str) -> &str {
    token_hash.get(..16).unwrap_or(token_hash)
}

/// GET /api/auth/sessions: the user's live sessions, newest first; `current` marks this browser's.
async fn sessions(
    State(state): State<AppState>,
    user: AuthUser,
    headers: HeaderMap,
) -> Result<Json<Value>> {
    let rows = sqlx::query_as::<
        _,
        (
            String,
            chrono::DateTime<chrono::Utc>,
            chrono::DateTime<chrono::Utc>,
            Option<String>,
            Option<String>,
        ),
    >(
        "SELECT token_hash, created_at, expires_at, user_agent, ip FROM sessions
         WHERE user_id = $1 AND expires_at > now() ORDER BY created_at DESC",
    )
    .bind(user.id)
    .fetch_all(&state.db)
    .await?;
    let current = session_hash(&headers);
    let list: Vec<Value> = rows
        .iter()
        .map(|(hash, created, expires, agent, ip)| {
            json!({
                "id": session_id(hash),
                "createdAt": created,
                "expiresAt": expires,
                "userAgent": agent,
                "ip": ip,
                "current": current.as_deref() == Some(hash.as_str()),
            })
        })
        .collect();
    Ok(Json(json!({ "sessions": list })))
}

/// DELETE /api/auth/sessions/{id}: logs that device out.
async fn delete_session(
    State(state): State<AppState>,
    user: AuthUser,
    axum::extract::Path(id): axum::extract::Path<String>,
) -> Result<StatusCode> {
    if id.len() != 16 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid session id"));
    }
    let n = sqlx::query("DELETE FROM sessions WHERE user_id = $1 AND left(token_hash, 16) = $2")
        .bind(user.id)
        .bind(&id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(err(StatusCode::NOT_FOUND, "Session not found"));
    }
    audit::record(
        &state.db,
        Some(user.id),
        &user.username,
        "session.revoke",
        &id,
        json!({}),
        None,
    )
    .await;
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
    // used up like at login, so a code that was seen once cannot be replayed
    let token = body.token.trim();
    let valid = token_ok(secret, t.twofa_last_token.as_deref(), token)?
        && sqlx::query("UPDATE users SET twofa_last_token = $1 WHERE id = $2 AND twofa_last_token IS DISTINCT FROM $1")
            .bind(token)
            .bind(user_id)
            .execute(db)
            .await?
            .rows_affected()
            == 1;
    if !valid {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid Token!"));
    }
    Ok(t)
}

async fn twofa_enable(
    State(state): State<AppState>,
    user: AuthUser,
    headers: HeaderMap,
    Json(body): Json<PasswordTokenBody>,
) -> Result<StatusCode> {
    if check_password_and_token(&state.db, user.id, &body)
        .await?
        .twofa_enabled
    {
        return Err(err(StatusCode::BAD_REQUEST, "2FA is already enabled."));
    }
    // one transaction: sessions opened without 2FA (possibly a thief's) never outlive enabling it
    let mut tx = state.db.begin().await?;
    sqlx::query("UPDATE users SET twofa_enabled = TRUE WHERE id = $1")
        .bind(user.id)
        .execute(&mut *tx)
        .await?;
    revoke_other_sessions(&mut *tx, user.id, &headers).await?;
    tx.commit().await?;
    audit::record(
        &state.db,
        Some(user.id),
        &user.username,
        "2fa.enable",
        "",
        json!({}),
        None,
    )
    .await;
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
    audit::record(
        &state.db,
        Some(user.id),
        &user.username,
        "2fa.disable",
        "",
        json!({}),
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

async fn twofa_verify(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<TokenBody>,
) -> Result<Json<Value>> {
    if !reauth_pass(user.id) {
        return Err(err(StatusCode::TOO_MANY_REQUESTS, rate_limit::MESSAGE));
    }
    let t = load_twofa(&state.db, user.id).await?;
    let valid = match t.twofa_secret.as_deref() {
        Some(secret) => token_ok(secret, t.twofa_last_token.as_deref(), &body.token)?,
        None => false,
    };
    Ok(Json(json!({ "valid": valid })))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vectors made with bcrypt (Python, prefix 2a) and Node crypto.scrypt using better-auth's parameters.
    #[test]
    fn upstream_hash_formats_verify() {
        let bcrypt = "$2a$10$iPAbh/2dySwygBqNXCXNDOW0g6zPTnqC8Mr6wWvE2NiEWERnIMyIS";
        assert!(verify_hash("password123", bcrypt));
        assert!(!verify_hash("password124", bcrypt));
        let salt = "0123456789abcdef0123456789abcdef";
        let scrypt = format!(
            "{salt}:e8b256b6f9f4b1641136a66d4a26ba41a47b6c8c9bad6aa4145559ffda45ece1f0f16dec8482a3e5545feada0ba62f2b05eeb943b750c9396874e1762c78d27d"
        );
        assert!(verify_hash("password123", &scrypt));
        assert!(!verify_hash("password124", &scrypt));
        // NFKC: the "fi" ligature normalizes to "fi" before hashing.
        let nfkc = format!(
            "{salt}:cb81a9e0cf83909be4a733582c5dfcb9e23daa50a1130786f741c9d8fb93e1f9835d389e5c63edc12a19ba00aa65be945c63fce9ce2eb1739a22c9da0f98c28d"
        );
        assert!(verify_hash("\u{fb01}-pass-1234", &nfkc));
        assert!(verify_hash("fi-pass-1234", &nfkc));
        assert!(!verify_hash("password123", "garbage"));
        assert!(!verify_hash("password123", "abc:"));
        // npm password-hash (Node crypto vectors), with and without the iteration field.
        assert!(verify_hash(
            "password123",
            "sha1$a1b2c3d4$1$1393490cbf0ee65b21b1cad4bb7a63933068841c"
        ));
        assert!(verify_hash(
            "password123",
            "sha1$a1b2c3d4$1393490cbf0ee65b21b1cad4bb7a63933068841c"
        ));
        assert!(verify_hash(
            "password123",
            "sha1$a1b2c3d4$3$905de33f2695c90085b147f17bca7923ab960ed6"
        ));
        assert!(!verify_hash(
            "password124",
            "sha1$a1b2c3d4$1$1393490cbf0ee65b21b1cad4bb7a63933068841c"
        ));
        assert!(!verify_hash("", "sha1$a1b2c3d4$1$x"));
    }

    // Runs in the unit-test binary, which cargo runs before the integration tests (same database).
    #[tokio::test]
    async fn initial_admin_is_created_only_when_no_user_exists() {
        let url = std::env::var("AUTH_TEST_DATABASE_URL")
            .unwrap_or_else(|_| "postgres://postgres:ruptime@localhost:55432/agent_auth".into());
        let db = ruptime_state::connect(&url).await.expect("connect test db");
        sqlx::query("TRUNCATE users CASCADE")
            .execute(&db)
            .await
            .expect("truncate");
        assert!(create_initial_admin(&db, "root", "short").await.is_err());
        create_initial_admin(&db, "root", "password123")
            .await
            .expect("create");
        create_initial_admin(&db, "second", "password123")
            .await
            .expect("no-op");
        let names: Vec<String> = sqlx::query_scalar("SELECT username FROM users")
            .fetch_all(&db)
            .await
            .expect("users");
        assert_eq!(names, ["root"]);
        assert!(
            verify_password(&db, "root", "password123")
                .await
                .expect("verify")
        );
    }
}
