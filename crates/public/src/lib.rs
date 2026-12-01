//! Public routes: status pages, push, badges, metrics, RSS. OWNER: public agent.
use axum::Router;
use kuma_state::AppState;

pub fn router() -> Router<AppState> {
    // STUB
    Router::new()
}
