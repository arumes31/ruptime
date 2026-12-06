//! Monitor type `postgres`. Upstream: server/monitor-types/postgres.js.
use std::str::FromStr;
use std::time::Instant;

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use sqlx::Connection;
use sqlx::postgres::{PgConnectOptions, PgConnection};

use crate::util::{cfg_str, elapsed_ms, query_or};

pub struct Postgres;

/// node-postgres refuses an explicitly empty password (`user:@host`).
fn has_empty_password(conn: &str) -> bool {
    url::Url::parse(conn).is_ok_and(|u| {
        !u.username().is_empty()
            && u.password().is_none()
            && conn.contains(&format!("{}:@", u.username()))
    })
}

#[async_trait]
impl MonitorType for Postgres {
    fn id(&self) -> &'static str {
        "postgres"
    }
    fn name(&self) -> &'static str {
        "PostgreSQL"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("databaseConnectionString", "Connection String")
                .required()
                .placeholder("postgres://username:password@host:port/database")
                .default_value("postgres://username:password@host:port/database"),
            Field::textarea("databaseQuery", "Query").placeholder("Example: SELECT 1"),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let conn = cfg_str(&ctx.monitor, "databaseConnectionString");
        let query = query_or(&ctx.monitor, "SELECT 1");
        let start = Instant::now();
        if has_empty_password(&conn) {
            anyhow::bail!("Password is undefined.");
        }
        let opts = PgConnectOptions::from_str(&conn)?;
        let mut c = PgConnection::connect_with(&opts).await?;
        let res = sqlx::raw_sql(sqlx::AssertSqlSafe(query.to_string()))
            .execute(&mut c)
            .await;
        // Closing errors are irrelevant once the query has run.
        let _ = c.close().await;
        res?;
        Ok(CheckResult::up("", Some(elapsed_ms(start))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_password_detection() {
        assert!(has_empty_password("postgres://user:@localhost/db"));
        assert!(!has_empty_password("postgres://user@localhost/db"));
        assert!(!has_empty_password("postgres://user:pw@localhost/db"));
    }
}
