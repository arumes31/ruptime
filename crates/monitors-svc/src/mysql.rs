//! Monitor type `mysql`. Upstream: server/monitor-types/mysql.js.
use std::str::FromStr;
use std::time::Instant;

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{ConditionVariable, Field};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use sqlx::mysql::{MySqlConnectOptions, MySqlConnection, MySqlRow};
use sqlx::{Connection, Row};

use crate::util::{
    cfg_str, elapsed_ms, has_conditions, query_or, result_vars, single_value_shape, string_var,
};

pub struct Mysql;

async fn run(conn: &str, password: &str, query: &str) -> anyhow::Result<Vec<MySqlRow>> {
    let mut opts = MySqlConnectOptions::from_str(conn)?;
    // `radiusPassword` overrides the connection string password (upstream backwards compatibility).
    if !password.is_empty() {
        opts = opts.password(password);
    }
    let mut c = MySqlConnection::connect_with(&opts).await?;
    let rows = sqlx::raw_sql(sqlx::AssertSqlSafe(query.to_string()))
        .fetch_all(&mut c)
        .await;
    let _ = c.close().await;
    Ok(rows?)
}

/// First column of the only row, as upstream's `String(value)` would render it.
pub(crate) fn single_value(rows: &[MySqlRow]) -> anyhow::Result<String> {
    single_value_shape(rows.len(), rows.first().map_or(0, Row::len))?;
    let v: Option<String> = rows[0].try_get_unchecked(0)?;
    Ok(v.unwrap_or_else(|| "null".into()))
}

#[async_trait]
impl MonitorType for Mysql {
    fn id(&self) -> &'static str {
        "mysql"
    }
    fn name(&self) -> &'static str {
        "MySQL/MariaDB"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("databaseConnectionString", "Connection String")
                .required()
                .placeholder("mysql://username:password@host:port/database")
                .default_value("mysql://username:password@host:port/database"),
            Field::password("radiusPassword", "Password"),
            Field::textarea("databaseQuery", "Query").placeholder("Example: SELECT 1"),
        ]
    }
    fn supports_conditions(&self) -> bool {
        true
    }
    fn condition_variables(&self) -> Vec<ConditionVariable> {
        vec![string_var("result")]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let m = &ctx.monitor;
        let start = Instant::now();
        let rows = run(
            &cfg_str(m, "databaseConnectionString"),
            &cfg_str(m, "radiusPassword"),
            query_or(m, "SELECT 1"),
        )
        .await
        .map_err(|e| anyhow::anyhow!("Database connection/query failed: {e}"))?;
        let ping = Some(elapsed_ms(start));
        if has_conditions(m) {
            let result = single_value(&rows)
                .map_err(|e| anyhow::anyhow!("Database connection/query failed: {e}"))?;
            // The engine evaluates `conditions` against `vars`.
            return Ok(CheckResult {
                vars: result_vars(result),
                ..CheckResult::up("Query did meet specified conditions", ping)
            });
        }
        Ok(CheckResult::up(format!("Rows: {}", rows.len()), ping))
    }
}
