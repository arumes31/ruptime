//! Monitor type `redis`. Upstream: server/monitor-types/redis.js.
use std::time::Instant;

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};

use crate::util::{cfg_str, elapsed_ms};

pub struct Redis;

/// `ignore_tls` maps to redis-rs' `#insecure` URL fragment for `rediss://` URLs.
fn connection_url(dsn: &str, ignore_tls: bool) -> String {
    if ignore_tls && dsn.starts_with("rediss://") && !dsn.contains('#') {
        format!("{dsn}#insecure")
    } else {
        dsn.to_string()
    }
}

#[async_trait]
impl MonitorType for Redis {
    fn id(&self) -> &'static str {
        "redis"
    }
    fn name(&self) -> &'static str {
        "Redis"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("databaseConnectionString", "Connection String")
                .required()
                .placeholder("redis://user:password@host:port")
                .default_value("redis://user:password@host:port"),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let url = connection_url(
            &cfg_str(&ctx.monitor, "databaseConnectionString"),
            ctx.monitor.ignore_tls,
        );
        let start = Instant::now();
        let client = redis::Client::open(url)?;
        let mut con = client.get_multiplexed_async_connection().await?;
        let pong: String = redis::cmd("PING").query_async(&mut con).await?;
        Ok(CheckResult::up(pong, Some(elapsed_ms(start))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn insecure_fragment() {
        assert_eq!(
            connection_url("rediss://h:6380", true),
            "rediss://h:6380#insecure"
        );
        assert_eq!(connection_url("rediss://h:6380", false), "rediss://h:6380");
        assert_eq!(connection_url("redis://h", true), "redis://h");
    }
}
