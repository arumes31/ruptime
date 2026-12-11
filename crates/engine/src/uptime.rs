//! Uptime calculator (upstream server/uptime-calculator.js).
//! Buckets live in `stat_minutely` / `stat_hourly` / `stat_daily`; the database is the source of truth,
//! so readers in other crates and the push endpoint need no shared in-memory state.
//! MAINTENANCE beats only count in `extras.maintenance` (neither up nor down); PENDING counts as down.
use std::collections::{BTreeMap, HashMap};

use chrono::{DateTime, Utc};
use ruptime_core::{ChartPoint, Status, UptimeSummary};
// Table names below come from `Period::table()` (fixed strings), never from input.
use sqlx::{AssertSqlSafe, PgPool, Row};

/// One aggregate bucket (a row of a stat table).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Bucket {
    pub up: i64,
    pub down: i64,
    pub avg_ping: f64,
    pub min_ping: f64,
    pub max_ping: f64,
    pub maintenance: i64,
}

impl Bucket {
    /// Upstream `update()` for one bucket. `ping = None` is upstream's NaN: counts the beat, not the ping.
    pub fn apply(&mut self, status: Status, ping: Option<f64>) {
        match status {
            Status::Maintenance => self.maintenance += 1,
            Status::Up => {
                self.up += 1;
                if let Some(p) = ping.filter(|p| !p.is_nan()) {
                    if self.up == 1 {
                        self.avg_ping = p;
                        self.min_ping = p;
                        self.max_ping = p;
                    } else {
                        let up = self.up as f64;
                        self.avg_ping = (self.avg_ping * (up - 1.0) + p) / up;
                        self.min_ping = self.min_ping.min(p);
                        self.max_ping = self.max_ping.max(p);
                    }
                }
            }
            Status::Down | Status::Pending => self.down += 1,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    Minute,
    Hour,
    Day,
}

impl Period {
    fn secs(self) -> i64 {
        match self {
            Period::Minute => 60,
            Period::Hour => 3600,
            Period::Day => 86400,
        }
    }
    fn limit(self) -> usize {
        match self {
            Period::Minute => 24 * 60,
            Period::Hour => 30 * 24,
            Period::Day => 365,
        }
    }
    fn table(self) -> &'static str {
        match self {
            Period::Minute => "stat_minutely",
            Period::Hour => "stat_hourly",
            Period::Day => "stat_daily",
        }
    }
    /// Bucket start (unix seconds, UTC) of `date`.
    pub fn key(self, date: DateTime<Utc>) -> i64 {
        let ts = date.timestamp();
        ts - ts.rem_euclid(self.secs())
    }
}

/// Upstream `UptimeDataResult`.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct UptimeData {
    pub uptime: f64,
    pub avg_ping: Option<f64>,
}

impl UptimeData {
    fn from_totals(up: i64, down: i64, ping_sum: f64) -> Self {
        UptimeData {
            uptime: if up + down == 0 {
                0.0
            } else {
                up as f64 / (up + down) as f64
            },
            avg_ping: if up == 0 {
                None
            } else {
                Some(ping_sum / up as f64)
            },
        }
    }
}

/// Bucket list of one period, capped like upstream's LimitQueue, plus the last written bucket.
#[derive(Debug, Clone, Default)]
struct Series {
    buckets: BTreeMap<i64, Bucket>,
    last: Option<Bucket>,
}

/// In-memory calculator: the pure core shared by the DB layer and the ported upstream tests.
#[derive(Debug, Clone, Default)]
pub struct Calculator {
    minutely: Series,
    hourly: Series,
    daily: Series,
}

impl Calculator {
    fn series(&self, p: Period) -> &Series {
        match p {
            Period::Minute => &self.minutely,
            Period::Hour => &self.hourly,
            Period::Day => &self.daily,
        }
    }
    fn series_mut(&mut self, p: Period) -> &mut Series {
        match p {
            Period::Minute => &mut self.minutely,
            Period::Hour => &mut self.hourly,
            Period::Day => &mut self.daily,
        }
    }

    /// Insert or replace a bucket (history load); evicts the oldest past the period limit.
    pub fn insert(&mut self, p: Period, key: i64, bucket: Bucket) {
        let s = self.series_mut(p);
        s.buckets.insert(key, bucket);
        while s.buckets.len() > p.limit() {
            s.buckets.pop_first();
        }
    }

    /// Upstream `update(status, ping, date)`.
    pub fn update(&mut self, status: Status, ping: Option<f64>, date: DateTime<Utc>) {
        for p in [Period::Minute, Period::Hour, Period::Day] {
            let key = p.key(date);
            let mut b = self
                .series(p)
                .buckets
                .get(&key)
                .copied()
                .unwrap_or_default();
            b.apply(status, ping);
            self.insert(p, key, b);
            self.series_mut(p).last = Some(b);
        }
    }

    fn range(p: Period, num: i64, now: DateTime<Utc>) -> anyhow::Result<(i64, i64)> {
        if num < 1 || num as usize > p.limit() {
            let (unit, max) = match p {
                Period::Minute => ("minutes", 1440),
                Period::Hour => ("hours", 720),
                Period::Day => ("days", 365),
            };
            anyhow::bail!("The maximum number of {unit} is {max}");
        }
        let key = p.key(now);
        Ok((key - p.secs() * (num - 1), key))
    }

    /// Upstream `getData(num, type)`: totals of the last `num` buckets, falling back to the last
    /// written bucket when the window is empty.
    pub fn get_data(&self, num: i64, p: Period, now: DateTime<Utc>) -> anyhow::Result<UptimeData> {
        let (start, end) = Self::range(p, num, now)?;
        let s = self.series(p);
        let (mut up, mut down, mut ping_sum) = (0, 0, 0.0);
        for b in s.buckets.range(start..=end).map(|(_, b)| b) {
            up += b.up;
            down += b.down;
            ping_sum += b.avg_ping * b.up as f64;
        }
        if up == 0 && down == 0 {
            return Ok(match s.last {
                Some(l) => UptimeData::from_totals(l.up, l.down, l.avg_ping * l.up as f64),
                None => UptimeData::default(),
            });
        }
        Ok(UptimeData::from_totals(up, down, ping_sum))
    }

    /// Upstream `getDataArray(num, type)`: buckets of the window, newest first.
    pub fn get_data_array(
        &self,
        num: i64,
        p: Period,
        now: DateTime<Utc>,
    ) -> anyhow::Result<Vec<(i64, Bucket)>> {
        let (start, end) = Self::range(p, num, now)?;
        Ok(self
            .series(p)
            .buckets
            .range(start..=end)
            .rev()
            .map(|(k, b)| (*k, *b))
            .collect())
    }
}

/// Map an hour count onto upstream's chart tiers: <=24h minutely, <=720h hourly, else daily.
fn tier(hours: i64) -> (Period, i64) {
    let hours = hours.max(1);
    if hours <= 24 {
        (Period::Minute, hours * 60)
    } else if hours <= 720 {
        (Period::Hour, hours)
    } else {
        (Period::Day, (hours / 24).min(365))
    }
}

fn row_bucket(row: &sqlx::postgres::PgRow) -> sqlx::Result<Bucket> {
    let extras: Option<serde_json::Value> = row.try_get("extras")?;
    Ok(Bucket {
        up: i64::from(row.try_get::<i32, _>("up")?),
        down: i64::from(row.try_get::<i32, _>("down")?),
        avg_ping: row.try_get::<Option<f64>, _>("ping")?.unwrap_or(0.0),
        min_ping: row.try_get::<Option<f64>, _>("ping_min")?.unwrap_or(0.0),
        max_ping: row.try_get::<Option<f64>, _>("ping_max")?.unwrap_or(0.0),
        maintenance: extras
            .as_ref()
            .and_then(|e| e.get("maintenance"))
            .and_then(serde_json::Value::as_i64)
            .unwrap_or(0),
    })
}

/// Load the window of one period for many monitors: one query for the window plus, for monitors
/// without rows there, one per coarser table for the last known bucket (upstream's "last data"
/// fallback, e.g. paused for longer than the table is kept; coarser tables are kept longer).
async fn load_many(
    db: &PgPool,
    ids: &[i64],
    p: Period,
    num: i64,
    now: DateTime<Utc>,
) -> anyhow::Result<HashMap<i64, Calculator>> {
    let (start, _) = Calculator::range(p, num, now)?;
    let mut calcs: HashMap<i64, Calculator> =
        ids.iter().map(|id| (*id, Calculator::default())).collect();
    let table = p.table();
    let rows = sqlx::query(AssertSqlSafe(format!(
        "SELECT monitor_id, timestamp, up, down, ping, ping_min, ping_max, extras FROM {table} WHERE monitor_id = ANY($1) AND timestamp >= $2 ORDER BY timestamp"
    )))
    .bind(ids)
    .bind(start)
    .fetch_all(db)
    .await?;
    for row in &rows {
        if let Some(c) = calcs.get_mut(&row.try_get::<i64, _>("monitor_id")?) {
            let b = row_bucket(row)?;
            c.insert(p, row.try_get("timestamp")?, b);
            // The newest bucket of the window is the last data (rows come oldest first).
            c.series_mut(p).last = Some(b);
        }
    }
    let mut missing: Vec<i64> = calcs
        .iter()
        .filter(|(_, c)| c.series(p).last.is_none())
        .map(|(id, _)| *id)
        .collect();
    let coarser = match p {
        Period::Minute => &[Period::Minute, Period::Hour, Period::Day][..],
        Period::Hour => &[Period::Hour, Period::Day],
        Period::Day => &[Period::Day],
    };
    for table in coarser.iter().map(|c| c.table()) {
        if missing.is_empty() {
            break;
        }
        let rows = sqlx::query(AssertSqlSafe(format!(
            "SELECT DISTINCT ON (monitor_id) monitor_id, up, down, ping, ping_min, ping_max, extras FROM {table} WHERE monitor_id = ANY($1) ORDER BY monitor_id, timestamp DESC"
        )))
        .bind(&missing)
        .fetch_all(db)
        .await?;
        for row in &rows {
            let id: i64 = row.try_get("monitor_id")?;
            if let Some(c) = calcs.get_mut(&id) {
                c.series_mut(p).last = Some(row_bucket(row)?);
            }
            missing.retain(|m| *m != id);
        }
    }
    Ok(calcs)
}

async fn load(
    db: &PgPool,
    monitor_id: i64,
    p: Period,
    num: i64,
    now: DateTime<Utc>,
) -> anyhow::Result<Calculator> {
    Ok(load_many(db, &[monitor_id], p, num, now)
        .await?
        .remove(&monitor_id)
        .unwrap_or_default())
}

async fn data(db: &PgPool, monitor_id: i64, p: Period, num: i64) -> anyhow::Result<UptimeData> {
    let now = Utc::now();
    load(db, monitor_id, p, num, now)
        .await?
        .get_data(num, p, now)
}

/// `UptimeSummary` plus the 30-day / 1-year average pings computed with it (Prometheus windows).
#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub uptime: UptimeSummary,
    pub avg_ping_30d: Option<f64>,
    pub avg_ping_1y: Option<f64>,
}

/// Summaries of `ids`, in that order, with one query per bucket table instead of three per monitor.
pub async fn summary_many(db: &PgPool, ids: &[i64]) -> anyhow::Result<Vec<Summary>> {
    let now = Utc::now();
    let minutely = load_many(db, ids, Period::Minute, 1440, now).await?;
    // The 30-day window is the tail of the 365-day one.
    let daily = load_many(db, ids, Period::Day, 365, now).await?;
    let mut tls: HashMap<i64, (bool, Option<i64>, serde_json::Value)> = HashMap::new();
    for r in sqlx::query(
        "SELECT monitor_id, valid, days_remaining, chain FROM monitor_tls_info WHERE monitor_id = ANY($1)",
    )
    .bind(ids)
    .fetch_all(db)
    .await?
    {
        tls.insert(
            r.try_get("monitor_id")?,
            (
                r.try_get("valid")?,
                r.try_get("days_remaining")?,
                r.try_get("chain")?,
            ),
        );
    }
    ids.iter()
        .map(|&id| {
            let empty = Calculator::default();
            let m = minutely.get(&id).unwrap_or(&empty);
            let d = daily.get(&id).unwrap_or(&empty);
            let day = m.get_data(1440, Period::Minute, now)?;
            let month = d.get_data(30, Period::Day, now)?;
            let year = d.get_data(365, Period::Day, now)?;
            let tls = tls.remove(&id);
            Ok(Summary {
                uptime: UptimeSummary {
                    monitor_id: id,
                    uptime_24h: day.uptime,
                    uptime_30d: month.uptime,
                    uptime_1y: year.uptime,
                    avg_ping_24h: day.avg_ping,
                    cert_expiry_days: tls.as_ref().and_then(|t| t.1),
                    cert_valid: tls.as_ref().map(|t| t.0),
                    cert_chain: tls
                        .and_then(|t| serde_json::from_value(t.2).ok())
                        .unwrap_or_default(),
                },
                avg_ping_30d: month.avg_ping,
                avg_ping_1y: year.avg_ping,
            })
        })
        .collect()
}

pub async fn summary(db: &PgPool, monitor_id: i64) -> anyhow::Result<UptimeSummary> {
    summary_many(db, &[monitor_id])
        .await?
        .pop()
        .map(|s| s.uptime)
        .ok_or_else(|| anyhow::anyhow!("no summary for monitor {monitor_id}"))
}

/// Upstream `getData(hours, "hour")` (badge `h` durations): 0.0..=1.0 over the last `hours`
/// hourly buckets; errors beyond 720 ("The maximum number of hours is 720").
pub async fn uptime(db: &PgPool, monitor_id: i64, hours: i64) -> anyhow::Result<f64> {
    Ok(data(db, monitor_id, Period::Hour, hours).await?.uptime)
}

pub async fn avg_ping(db: &PgPool, monitor_id: i64, hours: i64) -> anyhow::Result<Option<f64>> {
    Ok(data(db, monitor_id, Period::Hour, hours).await?.avg_ping)
}

/// Upstream `getData(minutes, "minute")`: minutely buckets; errors beyond 1440 ("The maximum
/// number of minutes is 1440").
pub async fn uptime_minutes(db: &PgPool, monitor_id: i64, minutes: i64) -> anyhow::Result<f64> {
    Ok(data(db, monitor_id, Period::Minute, minutes).await?.uptime)
}

pub async fn avg_ping_minutes(
    db: &PgPool,
    monitor_id: i64,
    minutes: i64,
) -> anyhow::Result<Option<f64>> {
    Ok(data(db, monitor_id, Period::Minute, minutes)
        .await?
        .avg_ping)
}

/// Upstream `getData(days, "day")`: daily buckets; errors beyond 365 ("The maximum number of
/// days is 365").
pub async fn uptime_days(db: &PgPool, monitor_id: i64, days: i64) -> anyhow::Result<f64> {
    Ok(data(db, monitor_id, Period::Day, days).await?.uptime)
}

pub async fn avg_ping_days(db: &PgPool, monitor_id: i64, days: i64) -> anyhow::Result<Option<f64>> {
    Ok(data(db, monitor_id, Period::Day, days).await?.avg_ping)
}

/// Buckets of the last `hours`, newest first (upstream order). `ping` is `None` for buckets without UP beats.
pub async fn chart(db: &PgPool, monitor_id: i64, hours: i64) -> anyhow::Result<Vec<ChartPoint>> {
    chart_at(db, monitor_id, hours, 0).await
}

/// The chart of the `hours` ending `shift` hours ago. A shifted window takes the coarser tier of
/// `hours + shift`, since finer buckets are deleted sooner.
pub async fn chart_at(
    db: &PgPool,
    monitor_id: i64,
    hours: i64,
    shift: i64,
) -> anyhow::Result<Vec<ChartPoint>> {
    let (p, _) = tier(hours + shift);
    let num = match p {
        Period::Minute => hours * 60,
        Period::Hour => hours,
        Period::Day => (hours / 24).clamp(1, 365),
    };
    let now = Utc::now() - chrono::Duration::hours(shift);
    let calc = load(db, monitor_id, p, num, now).await?;
    let to_i32 = |v: i64| i32::try_from(v).unwrap_or(i32::MAX);
    Ok(calc
        .get_data_array(num, p, now)?
        .into_iter()
        .map(|(timestamp, b)| {
            let has_ping = b.up > 0;
            ChartPoint {
                timestamp,
                up: to_i32(b.up),
                down: to_i32(b.down),
                maintenance: to_i32(b.maintenance),
                ping: has_ping.then_some(b.avg_ping),
                ping_min: has_ping.then_some(b.min_ping),
                ping_max: has_ping.then_some(b.max_ping),
                ..Default::default()
            }
        })
        .collect())
}

/// Fill the 5th/50th/95th ping percentiles of each point from the raw UP beats of its bucket.
/// Points must be one bucket apart (as `chart` returns them, any order).
/// shortcut: one percentile query over the raw beats, so only for windows up to a week.
pub async fn add_percentiles(
    db: &PgPool,
    monitor_id: i64,
    points: &mut [ChartPoint],
) -> anyhow::Result<()> {
    let (Some(from), Some(to)) = (
        points.iter().map(|p| p.timestamp).min(),
        points.iter().map(|p| p.timestamp).max(),
    ) else {
        return Ok(());
    };
    let step = points
        .iter()
        .map(|p| p.timestamp)
        .filter(|t| *t > from)
        .min()
        .map_or(60, |t| t - from)
        .max(1);
    let rows: Vec<(i64, f64, f64, f64)> = sqlx::query_as(
        "SELECT $2 + floor((extract(epoch FROM time)::bigint - $2) / $4)::bigint * $4,
                percentile_cont(0.05) WITHIN GROUP (ORDER BY ping),
                percentile_cont(0.5) WITHIN GROUP (ORDER BY ping),
                percentile_cont(0.95) WITHIN GROUP (ORDER BY ping)
         FROM heartbeats
         WHERE monitor_id = $1 AND status = 1 AND ping IS NOT NULL
           AND time >= to_timestamp($2) AND time < to_timestamp($3 + $4)
         GROUP BY 1",
    )
    .bind(monitor_id)
    .bind(from)
    .bind(to)
    .bind(step)
    .fetch_all(db)
    .await?;
    let by_ts: HashMap<i64, (f64, f64, f64)> = rows
        .into_iter()
        .map(|(t, a, b, c)| (t, (a, b, c)))
        .collect();
    for p in points {
        if let Some((p5, p50, p95)) = by_ts.get(&p.timestamp) {
            (p.ping_p5, p.ping_p50, p.ping_p95) = (Some(*p5), Some(*p50), Some(*p95));
        }
    }
    Ok(())
}

/// Add one beat to the minutely, hourly and daily buckets. Each bucket is updated by a single
/// upsert, so concurrent writers (engine and push endpoint) cannot lose counts.
pub async fn record(
    db: &PgPool,
    monitor_id: i64,
    status: Status,
    ping: Option<f64>,
    date: DateTime<Utc>,
) -> anyhow::Result<()> {
    let mut tx = db.begin().await?;
    record_in(&mut tx, monitor_id, status, ping, date).await?;
    tx.commit().await?;
    Ok(())
}

/// `record` inside the caller's transaction (the engine stores the heartbeat in the same one).
/// The upsert is `Bucket::apply` in SQL: $3/$4/$5 count up/down/maintenance, $6 is the ping of an
/// UP beat (NULL otherwise) folded into the running average, min and max.
pub async fn record_in(
    tx: &mut sqlx::PgConnection,
    monitor_id: i64,
    status: Status,
    ping: Option<f64>,
    date: DateTime<Utc>,
) -> anyhow::Result<()> {
    let (up, down, maintenance) = match status {
        Status::Up => (1, 0, 0),
        Status::Down | Status::Pending => (0, 1, 0),
        Status::Maintenance => (0, 0, 1),
    };
    let ping = ping.filter(|p| status == Status::Up && !p.is_nan());
    for p in [Period::Day, Period::Hour, Period::Minute] {
        let table = p.table();
        sqlx::query(AssertSqlSafe(format!(
            "INSERT INTO {table} AS t (monitor_id, timestamp, up, down, ping, ping_min, ping_max, extras) \
             VALUES ($1, $2, $3, $4, COALESCE($6, 0), COALESCE($6, 0), COALESCE($6, 0), \
                     CASE WHEN $5 > 0 THEN jsonb_build_object('maintenance', $5) END) \
             ON CONFLICT (monitor_id, timestamp) DO UPDATE SET \
               up = t.up + $3, down = t.down + $4, \
               ping = CASE WHEN $6 IS NULL THEN t.ping WHEN t.up = 0 THEN $6 \
                           ELSE (COALESCE(t.ping, 0) * t.up + $6) / (t.up + 1) END, \
               ping_min = CASE WHEN $6 IS NULL THEN t.ping_min WHEN t.up = 0 THEN $6 \
                               ELSE LEAST(COALESCE(t.ping_min, 0), $6) END, \
               ping_max = CASE WHEN $6 IS NULL THEN t.ping_max WHEN t.up = 0 THEN $6 \
                               ELSE GREATEST(COALESCE(t.ping_max, 0), $6) END, \
               extras = CASE WHEN $5 > 0 THEN COALESCE(t.extras, '{{}}'::jsonb) || jsonb_build_object('maintenance', \
                               COALESCE((t.extras->>'maintenance')::bigint, 0) + $5) ELSE t.extras END"
        )))
        .bind(monitor_id)
        .bind(p.key(date))
        .bind(up)
        .bind(down)
        .bind(maintenance)
        .bind(ping)
        .execute(&mut *tx)
        .await?;
    }
    Ok(())
}

/// Upstream per-monitor pruning: minutely rows older than 24h, hourly rows older than 30 days.
pub async fn prune(db: &PgPool, monitor_id: i64, now: DateTime<Utc>) -> anyhow::Result<()> {
    let minute_cut = Period::Minute.key(now - chrono::Duration::hours(24));
    let hour_cut = Period::Hour.key(now - chrono::Duration::days(30));
    sqlx::query("DELETE FROM stat_minutely WHERE monitor_id = $1 AND timestamp < $2")
        .bind(monitor_id)
        .bind(minute_cut)
        .execute(db)
        .await?;
    sqlx::query("DELETE FROM stat_hourly WHERE monitor_id = $1 AND timestamp < $2")
        .bind(monitor_id)
        .bind(hour_cut)
        .execute(db)
        .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    //! Ported from upstream test/backend-test/test-uptime-calculator.js.
    use super::*;
    use Status::{Down, Maintenance, Pending, Up};
    use chrono::{Duration, TimeZone};

    fn at(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s)
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_else(|e| panic!("{s}: {e}"))
    }

    fn get24(c: &Calculator, now: DateTime<Utc>) -> UptimeData {
        c.get_data(1440, Period::Minute, now)
            .unwrap_or_else(|e| panic!("{e}"))
    }
    fn get7d(c: &Calculator, now: DateTime<Utc>) -> UptimeData {
        c.get_data(168, Period::Hour, now)
            .unwrap_or_else(|e| panic!("{e}"))
    }
    fn get30d(c: &Calculator, now: DateTime<Utc>) -> UptimeData {
        c.get_data(30, Period::Day, now)
            .unwrap_or_else(|e| panic!("{e}"))
    }
    fn get1y(c: &Calculator, now: DateTime<Utc>) -> UptimeData {
        c.get_data(365, Period::Day, now)
            .unwrap_or_else(|e| panic!("{e}"))
    }

    fn calc(beats: &[(Status, Option<f64>)], now: DateTime<Utc>) -> Calculator {
        let mut c = Calculator::default();
        for (s, p) in beats {
            c.update(*s, *p, now);
        }
        c
    }

    #[test]
    fn flat_status() {
        let mut b = Bucket::default();
        b.apply(Up, None);
        b.apply(Down, None);
        b.apply(Pending, None);
        b.apply(Maintenance, None);
        assert_eq!((b.up, b.down, b.maintenance), (1, 2, 1));
    }

    #[test]
    fn minutely_key() {
        let k = at("2023-08-12T20:46:00Z").timestamp();
        assert_eq!(Period::Minute.key(at("2023-08-12T20:46:00Z")), k);
        assert_eq!(Period::Minute.key(at("2023-08-12T20:46:01Z")), k);
        assert_eq!(Period::Minute.key(at("2023-08-12T20:46:59Z")), k);
    }

    #[test]
    fn daily_key() {
        let k = at("2023-08-12T00:00:00Z").timestamp();
        for s in [
            "2023-08-12T20:46:00Z",
            "2023-08-12T23:45:30Z",
            "2023-08-12T23:59:59Z",
            "2023-08-12T00:00:00Z",
        ] {
            assert_eq!(Period::Day.key(at(s)), k, "{s}");
        }
        // Timezone: Sat Dec 23 2023 05:38:39 GMT+0800 is still Dec 22 in UTC.
        let hk = DateTime::parse_from_rfc3339("2023-12-23T05:38:39+08:00")
            .map(|d| d.with_timezone(&Utc))
            .unwrap_or_default();
        assert_eq!(Period::Day.key(hk), at("2023-12-22T00:00:00Z").timestamp());
    }

    #[test]
    fn last_daily_tracks_up() {
        let c = calc(&[(Up, None)], Utc::now());
        assert_eq!(c.daily.last.map(|b| b.up), Some(1));
    }

    #[test]
    fn get_24_hour() {
        let mut now = at("2023-08-12T20:46:59Z");
        let d = get24(&Calculator::default(), now);
        assert_eq!((d.uptime, d.avg_ping), (0.0, None));

        let d = get24(&calc(&[(Up, Some(100.0))], now), now);
        assert_eq!((d.uptime, d.avg_ping), (1.0, Some(100.0)));
        let d = get24(&calc(&[(Up, Some(100.0)), (Up, Some(200.0))], now), now);
        assert_eq!((d.uptime, d.avg_ping), (1.0, Some(150.0)));
        let d = get24(
            &calc(
                &[(Up, Some(0.0)), (Up, Some(100.0)), (Up, Some(400.0))],
                now,
            ),
            now,
        );
        assert_eq!((d.uptime, d.avg_ping), (1.0, Some(166.666_666_666_666_66)));
        for s in [Maintenance, Pending, Down] {
            let d = get24(&calc(&[(s, None)], now), now);
            assert_eq!((d.uptime, d.avg_ping), (0.0, None), "{s:?}");
        }
        let d = get24(&calc(&[(Down, None), (Down, None)], now), now);
        assert_eq!((d.uptime, d.avg_ping), (0.0, None));
        let d = get24(&calc(&[(Down, None), (Up, Some(0.5))], now), now);
        assert_eq!((d.uptime, d.avg_ping), (0.5, Some(0.5)));
        let d = get24(&calc(&[(Up, Some(123.0)), (Down, None)], now), now);
        assert_eq!((d.uptime, d.avg_ping), (0.5, Some(123.0)));

        let c = calc(
            &[
                (Up, Some(0.0)),
                (Up, Some(0.0)),
                (Up, Some(0.0)),
                (Up, Some(1.0)),
                (Down, None),
            ],
            now,
        );
        assert_eq!(
            get24(&c, now),
            UptimeData {
                uptime: 0.8,
                avg_ping: Some(0.25)
            }
        );
        // After 24 and 48 hours without data, the last bucket still answers.
        now += Duration::hours(24);
        assert_eq!(
            get24(&c, now),
            UptimeData {
                uptime: 0.8,
                avg_ping: Some(0.25)
            }
        );
        now += Duration::hours(24);
        assert_eq!(
            get24(&c, now),
            UptimeData {
                uptime: 0.8,
                avg_ping: Some(0.25)
            }
        );
    }

    #[test]
    fn get_7_day() {
        let mut now = at("2023-08-12T20:46:59Z");
        assert_eq!(get7d(&Calculator::default(), now).uptime, 0.0);
        let cases: [(&[Status], f64); 9] = [
            (&[Up], 1.0),
            (&[Up, Up], 1.0),
            (&[Up, Up, Up], 1.0),
            (&[Maintenance], 0.0),
            (&[Pending], 0.0),
            (&[Down], 0.0),
            (&[Down, Down], 0.0),
            (&[Down, Up], 0.5),
            (&[Up, Down], 0.5),
        ];
        for (beats, expected) in cases {
            let b: Vec<_> = beats.iter().map(|s| (*s, None)).collect();
            assert_eq!(get7d(&calc(&b, now), now).uptime, expected, "{beats:?}");
        }
        let c = calc(
            &[(Up, None), (Up, None), (Up, None), (Up, None), (Down, None)],
            now,
        );
        assert_eq!(get7d(&c, now).uptime, 0.8);
        now += Duration::days(7);
        assert_eq!(get7d(&c, now).uptime, 0.8);
    }

    #[test]
    fn get_30_day_one_check_per_day() {
        let mut now = at("2023-08-12T20:46:59Z");
        let mut c = Calculator::default();
        assert_eq!(get30d(&c, now).uptime, 0.0);
        let (mut up, mut down, mut flip) = (0, 0, true);
        for _ in 0..30 {
            now += Duration::days(1);
            if flip {
                c.update(Up, None, now);
                up += 1;
            } else {
                c.update(Down, None, now);
                down += 1;
            }
            assert_eq!(get30d(&c, now).uptime, f64::from(up) / f64::from(up + down));
            flip = !flip;
        }
        assert_eq!(get7d(&c, now).uptime, 3.0 / 7.0);
    }

    #[test]
    fn get_1_year_one_check_per_day() {
        let mut now = at("2023-08-12T20:46:59Z");
        let mut c = Calculator::default();
        assert_eq!(get1y(&c, now).uptime, 0.0);
        let mut flip = true;
        for _ in 0..365 {
            now += Duration::days(1);
            c.update(if flip { Up } else { Down }, None, now);
            flip = !flip;
        }
        assert_eq!(get1y(&c, now).uptime, 183.0 / 365.0);
        assert_eq!(get30d(&c, now).uptime, 15.0 / 30.0);
        assert_eq!(get7d(&c, now).uptime, 4.0 / 7.0);
    }

    /// "cleanup lookup should not create missing minutely/hourly buckets" (fixed variant).
    #[test]
    fn queue_keeps_full_window() {
        let start = at("2023-08-12T00:00:00Z");
        let mut c = Calculator::default();
        let ticks = 1440;
        let (mut m_end, mut h_end) = (start, start);
        for tick in 0..ticks {
            m_end = start + Duration::minutes(tick);
            h_end = start + Duration::hours(tick);
            c.insert(Period::Minute, Period::Minute.key(m_end), Bucket::default());
            c.insert(Period::Hour, Period::Hour.key(h_end), Bucket::default());
        }
        assert_eq!(
            c.get_data_array(1440, Period::Minute, m_end)
                .map(|v| v.len())
                .unwrap_or(0),
            1440
        );
        assert_eq!(
            c.get_data_array(720, Period::Hour, h_end)
                .map(|v| v.len())
                .unwrap_or(0),
            720
        );
    }

    #[test]
    fn limits() {
        let c = Calculator::default();
        let now = Utc::now();
        assert!(c.get_data(1441, Period::Minute, now).is_err());
        assert!(c.get_data(721, Period::Hour, now).is_err());
        assert!(c.get_data(366, Period::Day, now).is_err());
    }

    /// "Worst case scenario": a year of 20 s beats with random statuses.
    #[test]
    fn year_long_simulation() {
        let mut now = Utc
            .with_ymd_and_hms(2023, 8, 12, 20, 46, 59)
            .single()
            .unwrap_or_default();
        let actual_start = at("2023-08-13T00:00:00Z").timestamp();
        let mut c = Calculator::default();
        let (mut up, mut down) = (0_i64, 0_i64);
        let mut seed: u64 = 42;
        let mut i = 0;
        while i < 365 * 24 * 60 * 60 {
            now += Duration::seconds(20);
            seed = seed
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let counted = now.timestamp() > actual_start;
            let s = match seed >> 62 {
                0 => Up,
                1 => Down,
                2 => Maintenance,
                _ => Pending,
            };
            c.update(s, None, now);
            if counted {
                match s {
                    Up => up += 1,
                    Down | Pending => down += 1,
                    Maintenance => {}
                }
            }
            i += 20;
        }
        assert_eq!(c.minutely.buckets.len(), 1440);
        assert_eq!(c.daily.buckets.len(), 365);
        assert_eq!(get1y(&c, now).uptime, up as f64 / (up + down) as f64);
    }

    async fn test_db() -> anyhow::Result<PgPool> {
        let base = std::env::var("TEST_DATABASE_BASE")
            .unwrap_or_else(|_| "postgres://postgres:ruptime@localhost:55432".into());
        let db = sqlx::postgres::PgPoolOptions::new()
            .max_connections(2)
            .connect(&format!("{base}/agent_engine"))
            .await?;
        sqlx::migrate!("../../migrations").run(&db).await?;
        Ok(db)
    }

    async fn new_monitor(db: &PgPool) -> anyhow::Result<i64> {
        Ok(sqlx::query_scalar(
            "INSERT INTO monitors (name, type) VALUES ('uptime-unit', 'http') RETURNING id",
        )
        .fetch_one(db)
        .await?)
    }

    /// The SQL upsert of `record` keeps every bucket equal to `Bucket::apply` on the same beats.
    #[tokio::test]
    async fn record_upsert_matches_bucket_apply() -> anyhow::Result<()> {
        let db = test_db().await?;
        let id = new_monitor(&db).await?;
        let now = Utc::now();
        let beats = [
            (Up, None),
            (Up, Some(100.0)),
            (Up, Some(50.0)),
            (Down, None),
            (Maintenance, None),
            (Pending, None),
            (Up, Some(f64::NAN)),
            (Up, Some(300.0)),
            (Maintenance, None),
            (Up, Some(7.5)),
        ];
        let mut want = Bucket::default();
        for (s, ping) in beats {
            record(&db, id, s, ping, now).await?;
            want.apply(s, ping);
            for p in [Period::Minute, Period::Hour, Period::Day] {
                let table = p.table();
                let row = sqlx::query(AssertSqlSafe(format!(
                    "SELECT up, down, ping, ping_min, ping_max, extras FROM {table} WHERE monitor_id = $1 AND timestamp = $2"
                )))
                .bind(id)
                .bind(p.key(now))
                .fetch_one(&db)
                .await?;
                assert_eq!(row_bucket(&row)?, want, "{p:?} after {s:?} {ping:?}");
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn summary_many_equals_per_monitor_data() -> anyhow::Result<()> {
        let db = test_db().await?;
        let now = Utc::now();
        let (live, old, empty) = (
            new_monitor(&db).await?,
            new_monitor(&db).await?,
            new_monitor(&db).await?,
        );
        record(&db, live, Up, Some(10.0), now).await?;
        record(&db, live, Down, None, now).await?;
        record(&db, live, Up, Some(30.0), now - Duration::days(40)).await?;
        // Only data older than every window: the last-data fallback answers.
        record(&db, old, Up, Some(20.0), now - Duration::days(400)).await?;
        sqlx::query("INSERT INTO monitor_tls_info (monitor_id, valid, days_remaining) VALUES ($1, TRUE, 12)")
            .bind(live)
            .execute(&db)
            .await?;
        let ids = [live, old, empty];
        let many = summary_many(&db, &ids).await?;
        assert_eq!(many.len(), 3);
        for (s, id) in many.iter().zip(ids) {
            let day = data(&db, id, Period::Minute, 1440).await?;
            let month = data(&db, id, Period::Day, 30).await?;
            let year = data(&db, id, Period::Day, 365).await?;
            assert_eq!(s.uptime.monitor_id, id);
            assert_eq!(
                (s.uptime.uptime_24h, s.uptime.avg_ping_24h),
                (day.uptime, day.avg_ping)
            );
            assert_eq!(
                (s.uptime.uptime_30d, s.avg_ping_30d),
                (month.uptime, month.avg_ping)
            );
            assert_eq!(
                (s.uptime.uptime_1y, s.avg_ping_1y),
                (year.uptime, year.avg_ping)
            );
            assert_eq!(summary(&db, id).await?, s.uptime);
        }
        assert_eq!(
            (many[0].uptime.uptime_24h, many[0].uptime.avg_ping_24h),
            (0.5, Some(10.0))
        );
        assert_eq!(
            (many[0].uptime.uptime_1y, many[0].avg_ping_1y),
            (2.0 / 3.0, Some(20.0))
        );
        assert_eq!(
            (many[0].uptime.cert_valid, many[0].uptime.cert_expiry_days),
            (Some(true), Some(12))
        );
        assert_eq!(
            (many[1].uptime.uptime_24h, many[1].avg_ping_30d),
            (1.0, Some(20.0))
        );
        assert_eq!(many[2].uptime.uptime_1y, 0.0);
        Ok(())
    }

    #[test]
    fn tiers_follow_chart_handler() {
        assert_eq!(tier(24), (Period::Minute, 1440));
        assert_eq!(tier(168), (Period::Hour, 168));
        assert_eq!(tier(8760), (Period::Day, 365));
    }
}
