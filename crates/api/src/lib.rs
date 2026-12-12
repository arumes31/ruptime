//! Authenticated REST API + /api/ws live events. OWNER: api agent.
mod backup;
pub mod cloudflared;
mod infra;
mod maintenance;
mod mcp_tools;
mod monitors;
mod notifications;
mod pause_links;
mod public_api;
mod status_pages;
mod system;
#[cfg(test)]
mod tests;

use axum::extract::FromRequestParts;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::{Json, Router};
use ruptime_core::{ApiError, LiveEvent};
use ruptime_state::{AppState, EngineCmd};

/// Auth extractor for every route. Production uses `ruptime_auth::AuthUser`; tests plug in one that always passes.
pub(crate) trait Auth: FromRequestParts<AppState> + Send + 'static {
    /// The signed-in user, for re-authentication and the audit log; `None` for test extractors.
    fn user(&self) -> Option<&ruptime_auth::AuthUser> {
        None
    }
}
impl Auth for ruptime_auth::AuthUser {
    fn user(&self) -> Option<&ruptime_auth::AuthUser> {
        Some(self)
    }
}

pub fn router() -> Router<AppState> {
    routes::<ruptime_auth::AuthUser>()
}

fn routes<A: Auth>() -> Router<AppState> {
    Router::new()
        .merge(system::routes::<A>())
        .merge(monitors::routes::<A>())
        .merge(notifications::routes::<A>())
        .merge(infra::routes::<A>())
        .merge(maintenance::routes::<A>())
        .merge(status_pages::routes::<A>())
        .merge(backup::routes::<A>())
        .merge(public_api::routes::<A>())
        .merge(cloudflared::routes::<A>())
        .merge(pause_links::routes())
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum Error {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("{0}")]
    Forbidden(String),
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

pub(crate) type Result<T> = std::result::Result<T, Error>;

pub(crate) fn bad(msg: impl Into<String>) -> Error {
    Error::BadRequest(msg.into())
}

pub(crate) fn not_found(msg: impl Into<String>) -> Error {
    Error::NotFound(msg.into())
}

impl From<sqlx::Error> for Error {
    fn from(e: sqlx::Error) -> Self {
        match &e {
            sqlx::Error::RowNotFound => not_found("Not found"),
            sqlx::Error::Database(d) if d.is_foreign_key_violation() => {
                bad("Referenced item does not exist")
            }
            sqlx::Error::Database(d) if d.is_unique_violation() => Error::Conflict(format!(
                "Already exists ({})",
                d.constraint().unwrap_or("unique")
            )),
            _ => Error::Internal(e.into()),
        }
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, error) = match &self {
            Error::BadRequest(m) => (StatusCode::BAD_REQUEST, m.clone()),
            Error::NotFound(m) => (StatusCode::NOT_FOUND, m.clone()),
            Error::Conflict(m) => (StatusCode::CONFLICT, m.clone()),
            Error::Forbidden(m) => (StatusCode::FORBIDDEN, m.clone()),
            // Logged in full; the client gets no internals (SQL, paths, hosts).
            Error::Internal(e) => {
                tracing::error!("api error: {e:#}");
                (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "Internal server error".to_string(),
                )
            }
        };
        (status, Json(ApiError { error })).into_response()
    }
}

/// JSON request body whose rejection (malformed / wrongly typed JSON) is a 400 `ApiError`, not axum's plain-text 422.
#[derive(axum::extract::FromRequest)]
#[from_request(via(axum::Json), rejection(Error))]
pub(crate) struct Body<T>(pub T);

impl From<axum::extract::rejection::JsonRejection> for Error {
    fn from(r: axum::extract::rejection::JsonRejection) -> Self {
        bad(r.body_text())
    }
}

/// Path parameters; a malformed value is a 400 `ApiError`.
#[derive(axum::extract::FromRequestParts)]
#[from_request(via(axum::extract::Path), rejection(Error))]
pub(crate) struct Path<T>(pub T);

impl From<axum::extract::rejection::PathRejection> for Error {
    fn from(r: axum::extract::rejection::PathRejection) -> Self {
        bad(r.body_text())
    }
}

/// Query string; a malformed value is a 400 `ApiError`.
#[derive(axum::extract::FromRequestParts)]
#[from_request(via(axum::extract::Query), rejection(Error))]
pub(crate) struct Query<T>(pub T);

impl From<axum::extract::rejection::QueryRejection> for Error {
    fn from(r: axum::extract::rejection::QueryRejection) -> Self {
        bad(r.body_text())
    }
}

/// `{msg}` response body (notification / docker / remote browser tests).
#[derive(serde::Serialize)]
pub(crate) struct Msg {
    pub msg: String,
}

pub(crate) fn engine(state: &AppState, cmd: EngineCmd) {
    if state.engine.send(cmd).is_err() {
        tracing::warn!("engine is not running");
    }
}

/// Broadcast to /api/ws clients; no subscribers is fine.
pub(crate) fn emit(state: &AppState, ev: LiveEvent) {
    let _ = state.events.send(ev);
}

/// Upstream `genSecret`: random string over [A-Za-z0-9].
pub(crate) fn gen_secret(len: usize) -> String {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    (0..len)
        .map(|_| CHARS[rand::random_range(0..CHARS.len())] as char)
        .collect()
}
