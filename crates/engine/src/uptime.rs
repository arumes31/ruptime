use kuma_core::{ChartPoint, UptimeSummary};
use sqlx::PgPool;

pub async fn summary(_db: &PgPool, monitor_id: i64) -> anyhow::Result<UptimeSummary> {
    // STUB
    Ok(UptimeSummary { monitor_id, ..Default::default() })
}

/// 0.0..=1.0 over the last `hours`.
pub async fn uptime(_db: &PgPool, _monitor_id: i64, _hours: i64) -> anyhow::Result<f64> {
    // STUB
    Ok(0.0)
}

pub async fn avg_ping(_db: &PgPool, _monitor_id: i64, _hours: i64) -> anyhow::Result<Option<f64>> {
    // STUB
    Ok(None)
}

pub async fn chart(_db: &PgPool, _monitor_id: i64, _hours: i64) -> anyhow::Result<Vec<ChartPoint>> {
    // STUB
    Ok(vec![])
}
