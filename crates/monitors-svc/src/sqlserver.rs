//! Monitor type `sqlserver`. Upstream: server/monitor-types/mssql.js.
use std::time::Instant;

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{ConditionVariable, Field};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use tiberius::{Client, ColumnData, Config, Row};
use tokio::net::TcpStream;
use tokio_util::compat::TokioAsyncWriteCompatExt;

use crate::util::{
    cfg_str, elapsed_ms, has_conditions, query_or, result_vars, single_value_shape, string_var,
};

pub struct Sqlserver;

/// Rows of the first result set (upstream reads `result.recordset`).
async fn run(conn: &str, query: &str) -> anyhow::Result<Vec<Row>> {
    let config = Config::from_ado_string(conn)?;
    let tcp = TcpStream::connect(config.get_addr()).await?;
    tcp.set_nodelay(true)?;
    let mut client = Client::connect(config, tcp.compat_write()).await?;
    let rows = client
        .simple_query(query)
        .await?
        .into_first_result()
        .await?;
    let _ = client.close().await;
    Ok(rows)
}

/// JS `String(value)` of a cell, close enough for condition comparisons.
fn cell_to_string(c: &ColumnData<'_>) -> String {
    fn s<T: ToString>(v: &Option<T>) -> String {
        v.as_ref()
            .map_or_else(|| "null".into(), ToString::to_string)
    }
    match c {
        ColumnData::U8(v) => s(v),
        ColumnData::I16(v) => s(v),
        ColumnData::I32(v) => s(v),
        ColumnData::I64(v) => s(v),
        ColumnData::F32(v) => s(v),
        ColumnData::F64(v) => s(v),
        ColumnData::Bit(v) => s(v),
        ColumnData::String(v) => s(v),
        ColumnData::Guid(v) => s(v),
        ColumnData::Numeric(v) => s(v),
        ColumnData::Binary(None)
        | ColumnData::Xml(None)
        | ColumnData::DateTime(None)
        | ColumnData::SmallDateTime(None)
        | ColumnData::Time(None)
        | ColumnData::Date(None)
        | ColumnData::DateTime2(None)
        | ColumnData::DateTimeOffset(None) => "null".into(),
        other => format!("{other:?}"),
    }
}

#[async_trait]
impl MonitorType for Sqlserver {
    fn id(&self) -> &'static str {
        "sqlserver"
    }
    fn name(&self) -> &'static str {
        "Microsoft SQL Server"
    }
    fn fields(&self) -> Vec<Field> {
        const TEMPLATE: &str = "Server=<hostname>,<port>;Database=<your database>;User Id=<your user id>;Password=<your password>;Encrypt=<true/false>;TrustServerCertificate=<Yes/No>;Connection Timeout=<int>";
        vec![
            Field::text("databaseConnectionString", "Connection String")
                .required()
                .placeholder(TEMPLATE)
                .default_value(TEMPLATE),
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
        let fail = |e: anyhow::Error| anyhow::anyhow!("Database connection/query failed: {e}");
        let rows = run(
            &cfg_str(m, "databaseConnectionString"),
            query_or(m, "SELECT 1"),
        )
        .await
        .map_err(fail)?;
        let ping = Some(elapsed_ms(start));
        if has_conditions(m) {
            single_value_shape(rows.len(), rows.first().map_or(0, Row::len)).map_err(fail)?;
            let result = rows[0]
                .cells()
                .next()
                .map_or_else(|| "undefined".into(), |(_, c)| cell_to_string(c));
            return Ok(CheckResult {
                vars: result_vars(result),
                ..CheckResult::up("Query did meet specified conditions", ping)
            });
        }
        Ok(CheckResult::up(format!("Rows: {}", rows.len()), ping))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::borrow::Cow;

    #[test]
    fn cells_render_like_js() {
        assert_eq!(cell_to_string(&ColumnData::I32(Some(1))), "1");
        assert_eq!(cell_to_string(&ColumnData::I32(None)), "null");
        assert_eq!(
            cell_to_string(&ColumnData::String(Some(Cow::Borrowed("ok")))),
            "ok"
        );
        assert_eq!(cell_to_string(&ColumnData::Bit(Some(true))), "true");
        assert_eq!(cell_to_string(&ColumnData::DateTime(None)), "null");
    }
}
