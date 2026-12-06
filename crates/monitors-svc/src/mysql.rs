//! Monitor type `mysql`. Upstream: server/monitor-types/mysql.js.
use std::str::FromStr;
use std::time::Instant;

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{ConditionVariable, Field};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use sqlx::mysql::{MySqlConnectOptions, MySqlConnection, MySqlRow};
use sqlx::{Connection, Executor, Row, SqlSafeStr, Statement};

use crate::util::{
    cfg_str, elapsed_ms, has_conditions, query_or, result_vars, single_value_shape, string_var,
};

pub struct Mysql;

/// Rows of the result set; `None` when the statement returned no result set (mysql2 then hands
/// upstream an OK packet instead of an array).
async fn run(conn: &str, password: &str, query: &str) -> anyhow::Result<Option<Vec<MySqlRow>>> {
    let mut opts = MySqlConnectOptions::from_str(conn)?;
    // `radiusPassword` overrides the connection string password (upstream backwards compatibility).
    if !password.is_empty() {
        opts = opts.password(password);
    }
    let mut c = MySqlConnection::connect_with(&opts).await?;
    let rows = sqlx::raw_sql(sqlx::AssertSqlSafe(query.to_string()))
        .fetch_all(&mut c)
        .await;
    // sqlx reports an empty result set and "no result set" alike; the statement's columns tell
    // them apart. A statement that cannot be prepared is not a query either.
    let is_query = match &rows {
        Ok(r) if r.is_empty() => c
            .prepare(sqlx::AssertSqlSafe(query.to_string()).into_sql_str())
            .await
            .is_ok_and(|s| !s.columns().is_empty()),
        _ => true,
    };
    let _ = c.close().await;
    Ok(is_query.then_some(rows?))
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
            let result = single_value(rows.as_deref().unwrap_or_default())
                .map_err(|e| anyhow::anyhow!("Database connection/query failed: {e}"))?;
            // The engine evaluates `conditions` against `vars`.
            return Ok(CheckResult {
                vars: result_vars(result),
                ..CheckResult::up("Query did meet specified conditions", ping)
            });
        }
        let msg = match rows {
            Some(rows) => format!("Rows: {}", rows.len()),
            None => "No Error, but the result is not an array. Type: object".into(),
        };
        Ok(CheckResult::up(msg, ping))
    }
}
