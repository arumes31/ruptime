use chrono::{DateTime, Utc};
use kuma_core::Maintenance;
use sqlx::PgPool;

/// under-maintenance | scheduled | ended | inactive | unknown
pub fn status(_m: &Maintenance, _now: DateTime<Utc>) -> String {
    // STUB
    "unknown".into()
}

pub async fn is_under_maintenance(_db: &PgPool, _monitor_id: i64) -> anyhow::Result<bool> {
    // STUB
    Ok(false)
}
