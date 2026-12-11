//! Audit log: who changed what (logins, settings, API keys, sessions, MCP changes).
use axum::Json;
use axum::extract::{Query, State};
use ruptime_state::AppState;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{AuthUser, Result};

/// Records one entry; a failure is logged, never returned (the change itself already happened).
pub async fn record(
    db: &PgPool,
    user_id: Option<i64>,
    actor: &str,
    action: &str,
    target: &str,
    details: Value,
    ip: Option<&str>,
) {
    let res = sqlx::query(
        "INSERT INTO audit_log (user_id, actor, action, target, details, ip) VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(user_id)
    .bind(actor)
    .bind(action)
    .bind(target)
    .bind(details)
    .bind(ip)
    .execute(db)
    .await;
    if let Err(e) = res {
        tracing::error!("audit log: cannot record {action} {target}: {e:#}");
    }
}

#[derive(Deserialize)]
pub(crate) struct ListQuery {
    limit: Option<i64>,
    before: Option<i64>,
}

/// GET /api/audit-log?limit=&before=<id>: newest first.
pub(crate) async fn list(
    State(state): State<AppState>,
    _user: AuthUser,
    Query(q): Query<ListQuery>,
) -> Result<Json<Value>> {
    let rows = sqlx::query_as::<
        _,
        (
            i64,
            chrono::DateTime<chrono::Utc>,
            String,
            String,
            String,
            Value,
            Option<String>,
        ),
    >(
        "SELECT id, time, actor, action, target, details, ip FROM audit_log
         WHERE $2::bigint IS NULL OR id < $2 ORDER BY id DESC LIMIT $1",
    )
    .bind(q.limit.unwrap_or(100).clamp(1, 500))
    .bind(q.before)
    .fetch_all(&state.db)
    .await?;
    let entries: Vec<Value> = rows
        .into_iter()
        .map(|(id, time, actor, action, target, details, ip)| {
            json!({"id": id, "time": time, "actor": actor, "action": action, "target": target, "details": details, "ip": ip})
        })
        .collect();
    Ok(Json(json!({ "entries": entries })))
}
