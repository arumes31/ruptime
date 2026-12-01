//! GET/PUT /api/settings (upstream getSettings/setSettings socket handlers in server/server.js).
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use ruptime_core::JsonMap;
use ruptime_state::AppState;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{AuthUser, Result, auth_disabled, check_password};

/// Server-internal secrets that never leave or enter through this API.
const PRIVATE_KEYS: &[&str] = &["jwtSecret", "webpushPrivateVapidKey"];

/// Defaults applied when a key is unset (upstream src/pages/Settings.vue loadSettings, jobs/clear-old-data.js).
fn defaults() -> JsonMap {
    let Value::Object(map) = json!({
        "checkUpdate": true,
        "searchEngineIndex": false,
        "entryPage": "dashboard",
        "nscd": true,
        "prometheusApiEnabled": false,
        "keepDataPeriodDays": 365,
        "tlsExpiryNotifyDays": [7, 14, 21],
        "domainExpiryNotifyDays": [7, 14, 21],
        "trustProxy": false,
        "apiEnabled": false,
        "disableAuth": false,
    }) else {
        return JsonMap::new();
    };
    map
}

pub(crate) async fn trust_proxy(db: &PgPool) -> sqlx::Result<bool> {
    Ok(ruptime_state::get_setting(db, "trustProxy").await? == Some(Value::Bool(true)))
}

pub(crate) async fn get_settings(
    State(state): State<AppState>,
    _user: AuthUser,
) -> Result<Json<JsonMap>> {
    let rows = sqlx::query_as::<_, (String, Value)>("SELECT key, value FROM settings ORDER BY key")
        .fetch_all(&state.db)
        .await?;
    let mut map = defaults();
    for (k, v) in rows
        .into_iter()
        .filter(|(k, _)| !PRIVATE_KEYS.contains(&k.as_str()))
    {
        map.insert(k, v);
    }
    if map
        .get("serverTimezone")
        .is_none_or(|v| v.as_str().is_none_or(str::is_empty))
    {
        let tz = std::env::var("TZ")
            .ok()
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| "UTC".into());
        map.insert("serverTimezone".into(), Value::String(tz));
    }
    Ok(Json(map))
}

#[derive(Deserialize)]
pub(crate) struct PutSettings {
    settings: JsonMap,
    current_password: Option<String>,
}

pub(crate) async fn put_settings(
    State(state): State<AppState>,
    user: AuthUser,
    Json(body): Json<PutSettings>,
) -> Result<StatusCode> {
    // Upstream: only "auth enabled -> disable auth" needs the password (truthy check, like JS).
    let wants_disable = body.settings.get("disableAuth").is_some_and(truthy);
    if !auth_disabled(&state.db).await? && wants_disable {
        check_password(
            &state.db,
            user.id,
            body.current_password.as_deref().unwrap_or_default(),
        )
        .await?;
    }
    let mut tx = state.db.begin().await?;
    for (k, v) in body
        .settings
        .iter()
        .filter(|(k, _)| !PRIVATE_KEYS.contains(&k.as_str()))
    {
        sqlx::query("INSERT INTO settings (key, value) VALUES ($1, $2) ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value")
            .bind(k)
            .bind(v)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(StatusCode::NO_CONTENT)
}

fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}
