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

/// Rows of the first result set (upstream reads `result.recordset`); `None` when the statement
/// returned no result set at all.
async fn run(conn: &str, query: &str) -> anyhow::Result<Option<Vec<Row>>> {
    let config = Config::from_ado_string(conn)?;
    let tcp = TcpStream::connect(config.get_addr()).await?;
    tcp.set_nodelay(true)?;
    let mut client = Client::connect(config, tcp.compat_write()).await?;
    let rows = client.simple_query(query).await?.into_results().await?;
    let _ = client.close().await;
    Ok(rows.into_iter().next())
}

/// A date as `Date.prototype.toISOString()` prints it.
fn iso(dt: chrono::NaiveDateTime) -> String {
    dt.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()
}

/// A cell as the node `mssql` driver's value would print: numbers plain, dates as ISO 8601 UTC
/// (upstream's `String(Date)` is the locale form; ISO is the comparable one), binary as hex.
fn cell_to_string(c: &ColumnData<'static>) -> String {
    use tiberius::FromSql;
    fn s<T: ToString>(v: &Option<T>) -> String {
        v.as_ref()
            .map_or_else(|| "null".into(), ToString::to_string)
    }
    fn get<'a, T: FromSql<'a>>(c: &'a ColumnData<'static>) -> Option<T> {
        T::from_sql(c).ok().flatten()
    }
    let midnight = |d: chrono::NaiveDate| d.and_time(chrono::NaiveTime::MIN);
    match c {
        ColumnData::U8(v) => s(v),
        ColumnData::I16(v) => s(v),
        ColumnData::I32(v) => s(v),
        ColumnData::I64(v) => s(v),
        ColumnData::F32(v) => s(v),
        ColumnData::F64(v) => s(v),
        ColumnData::Bit(v) => s(v),
        ColumnData::String(v) => s(v),
        ColumnData::Guid(v) => v.map_or_else(|| "null".into(), |g| g.to_string().to_uppercase()),
        // JS numbers have no trailing zeros: 1.50 prints as 1.5.
        ColumnData::Numeric(Some(n)) => {
            let text = n.to_string();
            if text.contains('.') {
                text.trim_end_matches('0').trim_end_matches('.').into()
            } else {
                text
            }
        }
        ColumnData::Xml(Some(x)) => x.to_string(),
        ColumnData::Binary(Some(b)) => b.iter().map(|x| format!("{x:02x}")).collect(),
        ColumnData::DateTime(Some(_))
        | ColumnData::SmallDateTime(Some(_))
        | ColumnData::DateTime2(Some(_)) => {
            get::<chrono::NaiveDateTime>(c).map(iso).unwrap_or_default()
        }
        ColumnData::DateTimeOffset(Some(_)) => get::<chrono::DateTime<chrono::Utc>>(c)
            .map(|d| iso(d.naive_utc()))
            .unwrap_or_default(),
        ColumnData::Date(Some(_)) => get::<chrono::NaiveDate>(c)
            .map(|d| iso(midnight(d)))
            .unwrap_or_default(),
        // The driver returns a time of day as a Date on 1970-01-01.
        ColumnData::Time(Some(_)) => get::<chrono::NaiveTime>(c)
            .map(|t| iso(chrono::NaiveDate::default().and_time(t)))
            .unwrap_or_default(),
        ColumnData::Numeric(None)
        | ColumnData::Binary(None)
        | ColumnData::Xml(None)
        | ColumnData::DateTime(None)
        | ColumnData::SmallDateTime(None)
        | ColumnData::Time(None)
        | ColumnData::Date(None)
        | ColumnData::DateTime2(None)
        | ColumnData::DateTimeOffset(None) => "null".into(),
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
            let rows = rows.unwrap_or_default();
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
        let msg = match rows {
            Some(rows) => format!("Rows: {}", rows.len()),
            None => "No Error, but the result is not an array. Type: undefined".into(),
        };
        Ok(CheckResult::up(msg, ping))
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

    #[test]
    fn dates_decimals_and_binary_are_not_debug_formatted() {
        use tiberius::IntoSql;
        let dt = chrono::NaiveDate::from_ymd_opt(2026, 12, 5)
            .and_then(|d| d.and_hms_milli_opt(13, 4, 5, 120))
            .unwrap();
        assert_eq!(cell_to_string(&dt.into_sql()), "2026-12-05T13:04:05.120Z");
        assert_eq!(
            cell_to_string(&dt.date().into_sql()),
            "2026-12-05T00:00:00.000Z"
        );
        assert_eq!(
            cell_to_string(&dt.time().into_sql()),
            "1970-01-01T13:04:05.120Z"
        );
        assert_eq!(
            cell_to_string(&dt.and_utc().into_sql()),
            "2026-12-05T13:04:05.120Z"
        );
        let num = |v, scale| {
            ColumnData::Numeric(Some(tiberius::numeric::Numeric::new_with_scale(v, scale)))
        };
        assert_eq!(cell_to_string(&num(150, 2)), "1.5");
        assert_eq!(cell_to_string(&num(-1005, 3)), "-1.005");
        assert_eq!(cell_to_string(&num(100, 0)), "100");
        assert_eq!(
            cell_to_string(&ColumnData::Binary(Some(Cow::Borrowed(&[0xde, 0xad])))),
            "dead"
        );
    }
}
