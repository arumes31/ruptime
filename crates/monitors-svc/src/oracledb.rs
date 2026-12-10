//! Monitor type `oracledb`. Upstream: server/monitor-types/oracledb.js.
//! Needs Oracle client libraries at runtime, so the driver sits behind the off-by-default `oracle` feature.
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{ConditionVariable, Field};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};

use crate::util::string_var;

pub struct Oracledb;

/// (row count message, single value of the conditions path) from a blocking query.
#[cfg(feature = "oracle")]
fn run(
    conn: &str,
    user: &str,
    pass: &str,
    query: &str,
    single: bool,
    timeout: std::time::Duration,
) -> anyhow::Result<String> {
    // The oracle crate has no connect timeout: `watched` gives up waiting on a hung connect and caps how many
    // driver threads may run at once; the call timeout bounds every round trip after it.
    let c = oracle::Connection::connect(user.trim(), pass.trim(), conn.trim())?;
    c.set_call_timeout(Some(timeout))?;
    let rows: Vec<oracle::Row> = c.query(query, &[])?.collect::<Result<_, _>>()?;
    let _ = c.close();
    if !single {
        return Ok(format!("Rows: {}", rows.len()));
    }
    crate::util::single_value_shape(rows.len(), rows.first().map_or(0, |r| r.sql_values().len()))?;
    let v: Option<String> = rows[0].get(0)?;
    Ok(v.unwrap_or_else(|| "null".into()))
}

/// Blocking driver calls running now, hung ones included (a hung connect has no timeout and cannot be
/// cancelled). Counted from before the spawn until the call returns, so neither concurrent checks nor
/// aborted ones can get past [`MAX_RUNNING`].
static RUNNING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// More driver calls than this at once and new checks fail at once instead of tying up another thread.
const MAX_RUNNING: usize = 16;

/// Releases its slot in [`RUNNING`] when dropped (the blocking call returned or panicked).
struct Slot;

impl Drop for Slot {
    fn drop(&mut self) {
        RUNNING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Runs `f` on a blocking thread and gives up waiting after `limit`; the thread keeps its slot
/// until `f` returns.
#[cfg_attr(not(feature = "oracle"), allow(dead_code))]
async fn watched<T: Send + 'static>(
    limit: std::time::Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> anyhow::Result<T> {
    use std::sync::atomic::Ordering::SeqCst;
    let taken = RUNNING.try_update(SeqCst, SeqCst, |n| (n < MAX_RUNNING).then_some(n + 1));
    if taken.is_err() {
        anyhow::bail!(
            "{MAX_RUNNING} Oracle connections are still running or hang; not starting another"
        );
    }
    let slot = Slot;
    let task = tokio::task::spawn_blocking(move || {
        let _slot = slot;
        f()
    });
    match tokio::time::timeout(limit, task).await {
        Ok(joined) => Ok(joined?),
        Err(_) => anyhow::bail!("Database connection timed out"),
    }
}

#[async_trait]
impl MonitorType for Oracledb {
    fn id(&self) -> &'static str {
        "oracledb"
    }
    fn name(&self) -> &'static str {
        "Oracle Database"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("databaseConnectionString", "Connection String")
                .required()
                .placeholder("localhost:1521/FREEPDB1")
                .default_value("localhost:1521/FREEPDB1"),
            Field::text("basic_auth_user", "Username").required(),
            Field::password("basic_auth_pass", "Password").required(),
            Field::textarea("databaseQuery", "Query").placeholder("Example: SELECT 1 FROM DUAL"),
        ]
    }
    fn supports_conditions(&self) -> bool {
        true
    }
    fn condition_variables(&self) -> Vec<ConditionVariable> {
        vec![string_var("result")]
    }
    #[cfg(feature = "oracle")]
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        use crate::util::{cfg_str, elapsed_ms, has_conditions, query_or, result_vars};
        let m = &ctx.monitor;
        let single = has_conditions(m);
        let (conn, user, pass) = (
            cfg_str(m, "databaseConnectionString"),
            cfg_str(m, "basic_auth_user"),
            cfg_str(m, "basic_auth_pass"),
        );
        let query = query_or(m, "SELECT 1 FROM DUAL").to_string();
        // At least 1 ms (0 would mean no limit); a NaN timeout falls back to 48 s.
        let timeout = std::time::Duration::try_from_secs_f64(m.timeout.clamp(0.001, 86_400.0))
            .unwrap_or(std::time::Duration::from_secs(48));
        let start = std::time::Instant::now();
        // A grace period over the driver's own call timeout.
        let limit = timeout + std::time::Duration::from_secs(5);
        let out = watched(limit, move || {
            run(&conn, &user, &pass, &query, single, timeout)
        })
        .await?
        .map_err(|e| anyhow::anyhow!("Database connection/query failed: {e}"))?;
        let ping = Some(elapsed_ms(start));
        if single {
            // The engine evaluates `conditions` against `vars`.
            return Ok(CheckResult {
                vars: result_vars(out),
                ..CheckResult::up("Query did meet specified conditions", ping)
            });
        }
        Ok(CheckResult::up(out, ping))
    }
    #[cfg(not(feature = "oracle"))]
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        anyhow::bail!("Oracle support not compiled in (build with the `oracle` cargo feature)")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering::SeqCst;
    use std::time::Duration;

    #[tokio::test]
    async fn hung_and_aborted_calls_keep_their_slot() {
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let rx = std::sync::Arc::new(std::sync::Mutex::new(rx));
        let block = || {
            let rx = rx.clone();
            move || {
                let _ = rx.lock().map(|r| r.recv());
            }
        };
        // Half time out, half are aborted while waiting (a monitor edit stops its check task).
        for i in 0..super::MAX_RUNNING {
            if i % 2 == 0 {
                assert!(
                    super::watched(Duration::from_millis(1), block())
                        .await
                        .is_err()
                );
            } else {
                let t = tokio::spawn(super::watched(Duration::from_secs(60), block()));
                tokio::time::sleep(Duration::from_millis(5)).await;
                t.abort();
            }
        }
        assert_eq!(super::RUNNING.load(SeqCst), super::MAX_RUNNING);
        let refused = super::watched(Duration::from_millis(1), || ()).await;
        assert!(refused.is_err_and(|e| e.to_string().contains("still running")));
        for _ in 0..super::MAX_RUNNING {
            let _ = tx.send(());
        }
        for _ in 0..200 {
            if super::RUNNING.load(SeqCst) == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(super::RUNNING.load(SeqCst), 0);
        assert_eq!(
            super::watched(Duration::from_secs(1), || 7).await.ok(),
            Some(7)
        );
    }
}
