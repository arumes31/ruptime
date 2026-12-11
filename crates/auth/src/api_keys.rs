//! API keys `uk<id>_<secret>` (upstream legacy server/model/api_key.js, auth.ts verifyLegacyAPIKey).
use axum::Json;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use chrono::{DateTime, Utc};
use ruptime_core::ApiKey;
use ruptime_state::AppState;
use serde_json::Value;
use sqlx::PgPool;

use crate::{AuthUser, Result, err, hash_secret, random_token, verify_secret};

/// What a key may do: `rest_read` (REST API), `mcp_read` (MCP read tools), `mcp_write` (MCP changes,
/// also gated by the "Allow changes" setting).
pub const SCOPES: [&str; 3] = ["rest_read", "mcp_read", "mcp_write"];

/// A verified API key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyAuth {
    pub user_id: i64,
    pub key_id: i64,
    pub scopes: Vec<String>,
}

impl KeyAuth {
    pub fn can(&self, scope: &str) -> bool {
        self.scopes.iter().any(|s| s == scope)
    }
}

/// Returns the user id owning an active, unexpired API key (any scope).
pub async fn verify_api_key(db: &PgPool, key: &str) -> Option<i64> {
    verify_key(db, key).await.map(|k| k.user_id)
}

/// An active, unexpired API key with its scopes.
pub async fn verify_key(db: &PgPool, key: &str) -> Option<KeyAuth> {
    match verify_ruptime_key(db, key).await {
        Some(k) => Some(k),
        None => verify_better_auth_key(db, key).await,
    }
}

/// Prefix of `api_keys.key_hash` for keys imported from upstream 3.x (better-auth api-key plugin).
pub const BETTER_AUTH_KEY_PREFIX: &str = "ba-sha256:";

/// better-auth's default key hasher: base64url (no padding) of SHA-256 of the whole key.
pub fn better_auth_key_hash(key: &str) -> String {
    use base64::Engine as _;
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(key.as_bytes());
    format!(
        "{BETTER_AUTH_KEY_PREFIX}{}",
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(digest)
    )
}

/// Keys imported from upstream 3.x are looked up by their hash, as better-auth does (high-entropy keys).
async fn verify_better_auth_key(db: &PgPool, key: &str) -> Option<KeyAuth> {
    if key.is_empty() {
        return None;
    }
    let user = sqlx::query_as::<_, (i64, i64, Vec<String>)>(
        "SELECT k.user_id, k.id, k.scopes FROM api_keys k JOIN users u ON u.id = k.user_id          WHERE k.key_hash = $1 AND k.active AND (k.expires IS NULL OR k.expires > now()) AND u.active",
    )
    .bind(better_auth_key_hash(key))
    .fetch_optional(db)
    .await
    .inspect_err(|e| tracing::error!("api key lookup failed: {e}"))
    .ok()?;
    if user.is_none() {
        tracing::warn!(target: "api-auth", "Failed API auth attempt: invalid API Key");
    }
    user.map(|(user_id, key_id, scopes)| KeyAuth {
        user_id,
        key_id,
        scopes,
    })
}

async fn verify_ruptime_key(db: &PgPool, key: &str) -> Option<KeyAuth> {
    let (id, secret) = key.strip_prefix("uk")?.split_once('_')?;
    let id: i64 = id.parse().ok()?;
    if secret.is_empty() {
        return None;
    }
    let row = sqlx::query_as::<_, (i64, String, Vec<String>)>(
        "SELECT k.user_id, k.key_hash, k.scopes FROM api_keys k JOIN users u ON u.id = k.user_id \
         WHERE k.id = $1 AND k.active AND (k.expires IS NULL OR k.expires > now()) AND u.active",
    )
    .bind(id)
    .fetch_optional(db)
    .await
    .inspect_err(|e| tracing::error!("api key lookup failed: {e}"))
    .ok()?;
    // Imported better-auth rows are only matched by hash lookup; their `ba-sha256:` value would otherwise
    // reach the scrypt branch of verify_secret (~32 MB per call, unauthenticated).
    let row = row.filter(|r| !r.1.starts_with(BETTER_AUTH_KEY_PREFIX));
    let ok = verify_secret(secret.to_string(), row.as_ref().map(|r| r.1.clone())).await;
    if !ok {
        tracing::warn!(target: "api-auth", "Failed API auth attempt: invalid API Key");
    }
    row.filter(|_| ok).map(|(user_id, _, scopes)| KeyAuth {
        user_id,
        key_id: id,
        scopes,
    })
}

type Row = (
    i64,
    String,
    bool,
    Option<DateTime<Utc>>,
    DateTime<Utc>,
    Vec<String>,
);

fn to_dto((id, name, active, expires, created, scopes): Row, key: Option<String>) -> ApiKey {
    ApiKey {
        id,
        name,
        active,
        expires,
        created_date: Some(created),
        key,
        scopes,
    }
}

pub(crate) async fn list(
    State(state): State<AppState>,
    user: AuthUser,
) -> Result<Json<Vec<ApiKey>>> {
    let rows = sqlx::query_as::<_, Row>(
        "SELECT id, name, active, expires, created_date, scopes FROM api_keys WHERE user_id = $1 ORDER BY id",
    )
    .bind(user.id)
    .fetch_all(&state.db)
    .await?;
    Ok(Json(rows.into_iter().map(|r| to_dto(r, None)).collect()))
}

pub(crate) async fn create(
    State(state): State<AppState>,
    user: AuthUser,
    Json(req): Json<ApiKey>,
) -> Result<Json<ApiKey>> {
    let name = req.name.trim();
    if name.is_empty() {
        return Err(err(StatusCode::BAD_REQUEST, "Name is required"));
    }
    // No scopes given (older clients, upstream): read-only on both.
    let scopes: Vec<String> = if req.scopes.is_empty() {
        vec!["rest_read".into(), "mcp_read".into()]
    } else {
        req.scopes.clone()
    };
    if let Some(bad) = scopes.iter().find(|s| !SCOPES.contains(&s.as_str())) {
        return Err(err(
            StatusCode::BAD_REQUEST,
            format!("Unknown scope: {bad}"),
        ));
    }
    let secret = random_token();
    let hash = hash_secret(secret.clone()).await?;
    let row = sqlx::query_as::<_, Row>(
        "INSERT INTO api_keys (user_id, name, key_hash, active, expires, scopes) VALUES ($1, $2, $3, TRUE, $4, $5) \
         RETURNING id, name, active, expires, created_date, scopes",
    )
    .bind(user.id)
    .bind(name)
    .bind(hash)
    // Upstream: an expiry in the past is dropped (the key never expires).
    .bind(req.expires.filter(|e| *e > Utc::now()))
    .bind(&scopes)
    .fetch_one(&state.db)
    .await?;
    crate::audit::record(
        &state.db,
        Some(user.id),
        &user.username,
        "api_key.create",
        &format!("#{} {name}", row.0),
        serde_json::json!({"scopes": scopes, "expires": row.3}),
        None,
    )
    .await;
    // Upstream turns on API key auth once a key exists.
    ruptime_state::set_setting(&state.db, "apiKeysEnabled", &Value::Bool(true)).await?;
    let key = format!("uk{}_{secret}", row.0);
    Ok(Json(to_dto(row, Some(key))))
}

async fn set_active(db: &PgPool, user: &AuthUser, id: i64, active: bool) -> Result<StatusCode> {
    let n = sqlx::query("UPDATE api_keys SET active = $1 WHERE id = $2 AND user_id = $3")
        .bind(active)
        .bind(id)
        .bind(user.id)
        .execute(db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(err(StatusCode::NOT_FOUND, "API key not found"));
    }
    let action = if active {
        "api_key.enable"
    } else {
        "api_key.disable"
    };
    crate::audit::record(
        db,
        Some(user.id),
        &user.username,
        action,
        &format!("#{id}"),
        serde_json::json!({}),
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn enable(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    set_active(&state.db, &user, id, true).await
}

pub(crate) async fn disable(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    set_active(&state.db, &user, id, false).await
}

pub(crate) async fn delete(
    State(state): State<AppState>,
    user: AuthUser,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    let n = sqlx::query("DELETE FROM api_keys WHERE id = $1 AND user_id = $2")
        .bind(id)
        .bind(user.id)
        .execute(&state.db)
        .await?
        .rows_affected();
    if n == 0 {
        return Err(err(StatusCode::NOT_FOUND, "API key not found"));
    }
    crate::audit::record(
        &state.db,
        Some(user.id),
        &user.username,
        "api_key.delete",
        &format!("#{id}"),
        serde_json::json!({}),
        None,
    )
    .await;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    #[test]
    fn better_auth_hash_is_base64url_sha256() {
        // sha256("test"), base64url without padding (better-auth defaultKeyHasher)
        assert_eq!(
            super::better_auth_key_hash("test"),
            "ba-sha256:n4bQgYhMfWWaL-qgxVrQFaO_TxsrC4Is0V1sFbDwCgg"
        );
    }
}
