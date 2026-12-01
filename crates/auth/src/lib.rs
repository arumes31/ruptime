//! Authentication, sessions, 2FA, API keys and settings. OWNER: auth agent.
use axum::extract::FromRequestParts;
use axum::http::StatusCode;
use axum::http::request::Parts;
use axum::Router;
use kuma_state::AppState;
use sqlx::PgPool;

pub fn router() -> Router<AppState> {
    // STUB
    Router::new()
}

/// Logged-in user. Rejects with 401 when there is no valid session (unless auth is disabled).
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub id: i64,
    pub username: String,
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = StatusCode;
    async fn from_request_parts(_parts: &mut Parts, _state: &AppState) -> Result<Self, Self::Rejection> {
        // STUB
        Err(StatusCode::UNAUTHORIZED)
    }
}

/// Returns the user id owning an active, unexpired API key.
pub async fn verify_api_key(_db: &PgPool, _key: &str) -> Option<i64> {
    // STUB
    None
}
