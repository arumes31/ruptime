//! GET/PUT /api/settings (upstream getSettings/setSettings socket handlers in server/server.js).
use axum::Json;
use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use ruptime_core::JsonMap;
use ruptime_state::AppState;
use serde::Deserialize;
use serde_json::{Value, json};
use sqlx::PgPool;

use crate::{AuthUser, Result, auth_disabled, check_password, err, session_hash};

/// Upstream's "general" settings (src/components/settings/*.vue, server.js setSettings) — the only keys this
/// API returns or accepts. Everything else in the table (jwtSecret, VAPID keys, apiKeysEnabled,
/// initServerTimezone, ...) is internal.
const GENERAL_KEYS: &[&str] = &[
    "apiEnabled",
    "checkBeta",
    "checkUpdate",
    "chromeExecutable",
    "disableAuth",
    "domainExpiryNotifyDays",
    "entraAutoProvision",
    "entryPage",
    "globalpingApiToken",
    "keepDataPeriodDays",
    "mcpEnabled",
    "mcpWriteEnabled",
    "nscd",
    "primaryBaseURL",
    "prometheusApiEnabled",
    "searchEngineIndex",
    "serverTimezone",
    "steamAPIKey",
    "tlsExpiryNotifyDays",
    "trustProxy",
];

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
        "mcpEnabled": true,
        "mcpWriteEnabled": false,
        "disableAuth": false,
        "entraAutoProvision": crate::entra::auto_provision_default(),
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
    let rows = sqlx::query_as::<_, (String, Value)>(
        "SELECT key, value FROM settings WHERE key = ANY($1) ORDER BY key",
    )
    .bind(GENERAL_KEYS)
    .fetch_all(&state.db)
    .await?;
    let mut map = defaults();
    map.extend(rows);
    // Same resolver as the engine (env TZ, then the setting, then UTC).
    let tz = ruptime_engine::server_timezone(&state.db).await;
    map.insert("serverTimezone".into(), Value::String(tz));
    Ok(Json(map))
}

#[derive(Deserialize)]
pub(crate) struct PutSettings {
    settings: JsonMap,
    current_password: Option<String>,
}

/// `keepDataPeriodDays` as a whole number of days in 0..=36500 (the retention job's upper bound);
/// numeric strings count, anything else is rejected.
fn keep_data_period(v: &Value) -> Option<Value> {
    let days = match v {
        Value::Number(n) => n.as_f64(),
        Value::String(s) => s.trim().parse::<f64>().ok(),
        _ => None,
    }
    .filter(|d| d.is_finite())?;
    Some(Value::from(days.trunc().clamp(0.0, 36500.0) as i64))
}

pub(crate) async fn put_settings(
    State(state): State<AppState>,
    user: AuthUser,
    headers: HeaderMap,
    Json(mut body): Json<PutSettings>,
) -> Result<StatusCode> {
    // Upstream: only "auth enabled -> disable auth" needs the password (truthy check, like JS).
    let was_disabled = auth_disabled(&state.db).await?;
    let wants_disable = body.settings.get("disableAuth").map(truthy);
    if !was_disabled && wants_disable == Some(true) {
        check_password(
            &state.db,
            user.id,
            body.current_password.as_deref().unwrap_or_default(),
        )
        .await?;
    }
    if let Some(tz) = body.settings.get("serverTimezone")
        && !tz.is_null()
        && tz.as_str() != Some("")
        && tz
            .as_str()
            .is_none_or(|t| t.parse::<chrono_tz::Tz>().is_err())
    {
        return Err(err(StatusCode::BAD_REQUEST, "Invalid timezone"));
    }
    if let Some(v) = body.settings.get_mut("keepDataPeriodDays") {
        *v = keep_data_period(v)
            .ok_or_else(|| err(StatusCode::BAD_REQUEST, "Invalid keepDataPeriodDays"))?;
    }
    let mut tx = state.db.begin().await?;
    // Names only: some settings hold secrets.
    let mut changed: Vec<&str> = vec![];
    for (k, v) in body
        .settings
        .iter()
        .filter(|(k, _)| GENERAL_KEYS.contains(&k.as_str()))
    {
        let old: Option<Value> = sqlx::query_scalar("SELECT value FROM settings WHERE key = $1")
            .bind(k)
            .fetch_optional(&mut *tx)
            .await?;
        if old.as_ref() != Some(v) {
            changed.push(k);
        }
        sqlx::query("INSERT INTO settings (key, value) VALUES ($1, $2) ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value")
            .bind(k)
            .bind(v)
            .execute(&mut *tx)
            .await?;
    }
    // Auth switched back on: everyone who got in without a login is logged out (GHSA-23q2-5gf8-gjpp).
    if was_disabled && wants_disable == Some(false) {
        sqlx::query("DELETE FROM sessions WHERE token_hash IS DISTINCT FROM $1")
            .bind(session_hash(&headers))
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    if !changed.is_empty() {
        crate::audit::record(
            &state.db,
            Some(user.id),
            &user.username,
            "settings.change",
            "",
            serde_json::json!({ "keys": changed }),
            None,
        )
        .await;
    }
    if body.settings.contains_key("checkUpdate") {
        crate::update_check::wake();
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keep_data_period_is_clamped() {
        let k = |v: Value| keep_data_period(&v);
        assert_eq!(k(json!(180)), Some(json!(180)));
        assert_eq!(k(json!(-5)), Some(json!(0)));
        assert_eq!(k(json!(1e12)), Some(json!(36500)));
        assert_eq!(k(json!(30.7)), Some(json!(30)));
        assert_eq!(k(json!(" 90 ")), Some(json!(90)));
        assert_eq!(k(json!("abc")), None);
        assert_eq!(k(Value::Null), None);
    }
}
