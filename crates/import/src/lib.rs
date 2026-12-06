//! Import an upstream database (SQLite `kuma.db`, or MariaDB/MySQL by URL) into ruptime's PostgreSQL schema.
//!
//! Both sources are read into JSON row maps (`Rec`), so one mapping serves SQLite and MySQL. Ids are kept so
//! every reference stays valid; Postgres sequences are reset afterwards. Everything runs in one transaction.
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};

use anyhow::{Context, bail};
use base64::Engine;
use chrono::{DateTime, NaiveDate, NaiveDateTime, TimeZone, Utc};
use serde_json::{Map, Value, json};
use sqlx::mysql::{MySqlPool, MySqlPoolOptions, MySqlRow};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePool, SqlitePoolOptions, SqliteRow};
use sqlx::{Column, PgPool, Postgres, QueryBuilder, Row, Transaction, TypeInfo, ValueRef};

/// One source row: column name -> value (SQLite storage classes / MySQL types as JSON; datetimes as
/// `YYYY-MM-DD HH:MM:SS[.fff]` text).
type Rec = Map<String, Value>;
type Tx<'a> = Transaction<'a, Postgres>;

/// What was imported (rows per ruptime table) and what was skipped.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ImportReport {
    pub counts: BTreeMap<&'static str, u64>,
    pub warnings: Vec<String>,
}

impl ImportReport {
    fn add(&mut self, table: &'static str, n: u64) {
        *self.counts.entry(table).or_default() += n;
    }
    fn warn(&mut self, msg: impl Into<String>) {
        self.warnings.push(msg.into());
    }
}

impl fmt::Display for ImportReport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(f, "Imported rows:")?;
        for (table, n) in &self.counts {
            writeln!(f, "  {table}: {n}")?;
        }
        if !self.warnings.is_empty() {
            writeln!(f, "Warnings:")?;
            for w in &self.warnings {
                writeln!(f, "  - {w}")?;
            }
        }
        Ok(())
    }
}

/// Options for [`import_upstream`].
#[derive(Debug, Clone, Default)]
pub struct ImportOptions {
    /// Upstream's better-auth secret (env `UPTIME_KUMA_AUTH_SECRET`, or `authSecret` in `data/db-config.json`),
    /// needed to decrypt 2FA secrets. For a SQLite source, `<db dir>/db-config.json` is read when unset.
    pub auth_secret: Option<String>,
}

enum Source {
    /// Pool and the directory of the database file (uploaded status page logos live in `<dir>/upload`).
    Sqlite(SqlitePool, PathBuf),
    MySql(MySqlPool),
}

impl Source {
    async fn open(source: &str) -> anyhow::Result<Self> {
        if let Some(rest) = source
            .strip_prefix("mysql://")
            .or_else(|| source.strip_prefix("mariadb://"))
        {
            let pool = MySqlPoolOptions::new()
                .max_connections(1)
                .connect(&format!("mysql://{rest}"))
                .await
                .context("Cannot connect to the upstream MariaDB/MySQL database")?;
            return Ok(Source::MySql(pool));
        }
        let path = Path::new(source);
        if !path.is_file() {
            bail!("Upstream database file not found: {source}");
        }
        let opts = SqliteConnectOptions::new().filename(path).read_only(true);
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(opts)
            .await
            .with_context(|| format!("Cannot open SQLite database {source}"))?;
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        Ok(Source::Sqlite(pool, dir))
    }

    /// `authSecret` from the `db-config.json` next to a SQLite database.
    fn db_config_secret(&self) -> Option<String> {
        let Source::Sqlite(_, dir) = self else {
            return None;
        };
        let text = std::fs::read_to_string(dir.join("db-config.json")).ok()?;
        let config: Value = serde_json::from_str(&text).ok()?;
        config["authSecret"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_string)
    }

    async fn tables(&self) -> anyhow::Result<HashSet<String>> {
        let rows = match self {
            Source::Sqlite(..) => {
                self.query("SELECT name FROM sqlite_master WHERE type = 'table'", &[])
                    .await?
            }
            Source::MySql(_) => {
                self.query(
                    "SELECT table_name AS name FROM information_schema.tables WHERE table_schema = DATABASE()",
                    &[],
                )
                .await?
            }
        };
        Ok(rows.iter().filter_map(|r| s(r, "name")).collect())
    }

    async fn query(&self, sql: &str, args: &[String]) -> anyhow::Result<Vec<Rec>> {
        let sql = sqlx::AssertSqlSafe(sql.to_string());
        match self {
            Source::Sqlite(pool, _) => {
                let mut q = sqlx::query(sql);
                for a in args {
                    q = q.bind(a.clone());
                }
                q.fetch_all(pool).await?.iter().map(sqlite_rec).collect()
            }
            Source::MySql(pool) => {
                let mut q = sqlx::query(sql);
                for a in args {
                    q = q.bind(a.clone());
                }
                q.fetch_all(pool).await?.iter().map(mysql_rec).collect()
            }
        }
    }
}

fn sqlite_rec(row: &SqliteRow) -> anyhow::Result<Rec> {
    let mut rec = Rec::new();
    for (i, col) in row.columns().iter().enumerate() {
        let raw = row.try_get_raw(i)?;
        // The value's own storage class (SQLite is dynamically typed), not the declared column type.
        let kind = if raw.is_null() {
            "NULL".to_string()
        } else {
            raw.type_info().name().to_string()
        };
        let v = match kind.as_str() {
            "NULL" => Value::Null,
            "INTEGER" => json!(row.try_get_unchecked::<i64, _>(i)?),
            "REAL" => json!(row.try_get_unchecked::<f64, _>(i)?),
            "BLOB" => Value::String(
                String::from_utf8_lossy(&row.try_get_unchecked::<Vec<u8>, _>(i)?).into_owned(),
            ),
            _ => Value::String(row.try_get_unchecked::<String, _>(i)?),
        };
        rec.insert(col.name().to_string(), v);
    }
    Ok(rec)
}

fn mysql_rec(row: &MySqlRow) -> anyhow::Result<Rec> {
    let mut rec = Rec::new();
    for (i, col) in row.columns().iter().enumerate() {
        let raw = row.try_get_raw(i)?;
        if raw.is_null() {
            rec.insert(col.name().to_string(), Value::Null);
            continue;
        }
        let kind = col.type_info().name().to_string();
        let v = if kind.contains("INT") || kind == "BOOLEAN" {
            if kind.contains("UNSIGNED") {
                json!(row.try_get_unchecked::<u64, _>(i)?)
            } else {
                json!(row.try_get_unchecked::<i64, _>(i)?)
            }
        } else if kind == "FLOAT" {
            json!(row.try_get_unchecked::<f32, _>(i)?)
        } else if kind == "DOUBLE" {
            json!(row.try_get_unchecked::<f64, _>(i)?)
        } else if kind == "DATETIME" || kind == "TIMESTAMP" {
            let t: NaiveDateTime = row.try_get_unchecked(i)?;
            Value::String(t.format("%Y-%m-%d %H:%M:%S%.3f").to_string())
        } else if kind == "DATE" {
            let d: NaiveDate = row.try_get_unchecked(i)?;
            Value::String(d.format("%Y-%m-%d").to_string())
        } else {
            // Text, DECIMAL, JSON, ENUM and blobs arrive as bytes.
            Value::String(
                String::from_utf8_lossy(&row.try_get_unchecked::<Vec<u8>, _>(i)?).into_owned(),
            )
        };
        rec.insert(col.name().to_string(), v);
    }
    Ok(rec)
}

// ---- value helpers (tolerant of SQLite/MySQL differences and of columns missing in older schemas) ----

fn s(r: &Rec, k: &str) -> Option<String> {
    match r.get(k)? {
        Value::String(v) => Some(v.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}

fn i(r: &Rec, k: &str) -> Option<i64> {
    match r.get(k)? {
        Value::Number(n) => n.as_i64().or_else(|| n.as_f64().map(|f| f.round() as i64)),
        Value::String(v) => v.trim().parse::<f64>().ok().map(|f| f.round() as i64),
        Value::Bool(b) => Some(i64::from(*b)),
        _ => None,
    }
}

fn i32_(r: &Rec, k: &str) -> Option<i32> {
    i(r, k).and_then(|v| i32::try_from(v).ok())
}

fn f(r: &Rec, k: &str) -> Option<f64> {
    match r.get(k)? {
        Value::Number(n) => n.as_f64(),
        Value::String(v) => v.trim().parse().ok(),
        _ => None,
    }
}

fn b(r: &Rec, k: &str) -> Option<bool> {
    match r.get(k)? {
        Value::Bool(v) => Some(*v),
        Value::Number(n) => n.as_f64().map(|v| v != 0.0),
        Value::String(v) => match v.trim() {
            "1" | "true" => Some(true),
            "0" | "false" | "" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// Upstream stores UTC as `YYYY-MM-DD HH:MM:SS[.fff]` (also ISO strings and, for better-auth, epoch numbers).
fn parse_time(v: &Value) -> Option<DateTime<Utc>> {
    match v {
        Value::Number(n) => {
            let n = n.as_i64()?;
            if n > 100_000_000_000 {
                DateTime::from_timestamp_millis(n)
            } else {
                DateTime::from_timestamp(n, 0)
            }
        }
        Value::String(v) => naive(v).map(|t| t.and_utc()).or_else(|| {
            DateTime::parse_from_rfc3339(v.trim())
                .ok()
                .map(|t| t.to_utc())
        }),
        _ => None,
    }
}

fn naive(v: &str) -> Option<NaiveDateTime> {
    let v = v.trim().trim_end_matches('Z');
    for fmt in [
        "%Y-%m-%d %H:%M:%S%.f",
        "%Y-%m-%dT%H:%M:%S%.f",
        "%Y-%m-%d %H:%M",
        "%Y-%m-%dT%H:%M",
    ] {
        if let Ok(t) = NaiveDateTime::parse_from_str(v, fmt) {
            return Some(t);
        }
    }
    NaiveDate::parse_from_str(v, "%Y-%m-%d")
        .ok()
        .and_then(|d| d.and_hms_opt(0, 0, 0))
}

fn t(r: &Rec, k: &str) -> Option<DateTime<Utc>> {
    parse_time(r.get(k)?)
}

/// A JSON text column, parsed; non-text values are taken as they are.
fn j(r: &Rec, k: &str) -> Option<Value> {
    match r.get(k)? {
        Value::Null => None,
        Value::String(v) => serde_json::from_str(v).ok(),
        v => Some(v.clone()),
    }
}

/// Upstream's camelCase setting / config keys map to snake_case columns (redbean naming).
fn snake(key: &str) -> String {
    let mut out = String::with_capacity(key.len() + 4);
    for c in key.chars() {
        if c.is_ascii_uppercase() {
            out.push('_');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out
}

// ---- mapping tables ----

/// Type-specific monitor settings: upstream `Monitor.toJSON()` key (= ruptime config key, ADR-007).
/// The column is the key in snake_case.
const CONFIG_KEYS: &[&str] = &[
    "method",
    "headers",
    "body",
    "httpBodyEncoding",
    "keyword",
    "invertKeyword",
    "jsonPath",
    "jsonPathOperator",
    "expectedValue",
    "maxredirects",
    "packetSize",
    "location",
    "protocol",
    "subtype",
    "retryOnlyOnStatusCodeFailure",
    "domainExpiryNotification",
    "wsIgnoreSecWebsocketAcceptHeader",
    "wsSubprotocol",
    "dns_resolve_type",
    "dns_resolve_server",
    "docker_container",
    "mqttTopic",
    "mqttSuccessMessage",
    "mqttCheckType",
    "mqttUsername",
    "mqttPassword",
    "mqttWebsocketPath",
    "databaseConnectionString",
    "databaseQuery",
    "authMethod",
    "authWorkstation",
    "authDomain",
    "basic_auth_user",
    "basic_auth_pass",
    "oauth_client_id",
    "oauth_client_secret",
    "oauth_token_url",
    "oauth_scopes",
    "oauth_audience",
    "oauth_auth_method",
    "bearer_token",
    "tlsCa",
    "tlsCert",
    "tlsKey",
    "grpcUrl",
    "grpcProtobuf",
    "grpcMethod",
    "grpcServiceName",
    "grpcEnableTls",
    "grpcBody",
    "grpcMetadata",
    "radiusUsername",
    "radiusPassword",
    "radiusSecret",
    "radiusCalledStationId",
    "radiusCallingStationId",
    "game",
    "gamedigGivenPortOnly",
    "gamedigToken",
    "kafkaProducerTopic",
    "kafkaProducerBrokers",
    "kafkaProducerSsl",
    "kafkaProducerAllowAutoTopicCreation",
    "kafkaProducerMessage",
    "kafkaProducerSaslOptions",
    "cacheBust",
    "screenshot_delay",
    "snmpOid",
    "snmpVersion",
    "snmpV3Username",
    "smtpSecurity",
    "rabbitmqNodes",
    "rabbitmqUsername",
    "rabbitmqPassword",
    "ntpStratumThreshold",
    "ntpTimeOffsetThreshold",
    "ntpRootDispersionThreshold",
    "ipFamily",
    "sftpPath",
    "sshAuthMethod",
    "sshUsername",
    "sshPassword",
    "sshPrivateKey",
    "sshPassphrase",
    "ping_numeric",
    "ping_count",
    "ping_per_request_timeout",
    "saveResponse",
    "saveErrorResponse",
    "responseMaxLength",
    "manual_status",
];

/// Stored as 0/1 upstream; ruptime's checkbox fields expect JSON booleans.
const BOOL_KEYS: &[&str] = &[
    "invertKeyword",
    "retryOnlyOnStatusCodeFailure",
    "domainExpiryNotification",
    "wsIgnoreSecWebsocketAcceptHeader",
    "grpcEnableTls",
    "gamedigGivenPortOnly",
    "kafkaProducerSsl",
    "kafkaProducerAllowAutoTopicCreation",
    "cacheBust",
    "ping_numeric",
    "saveResponse",
    "saveErrorResponse",
];

/// JSON text columns, stored parsed (upstream `toJSON()` parses them too).
const JSON_KEYS: &[&str] = &[
    "kafkaProducerBrokers",
    "kafkaProducerSaslOptions",
    "rabbitmqNodes",
];

/// Upstream "general" settings ruptime knows (ruptime-auth GENERAL_KEYS) minus `disableAuth`: upstream
/// users are not imported, so switching authentication off would leave the instance open.
const SETTING_KEYS: &[&str] = &[
    "apiEnabled",
    "checkBeta",
    "checkUpdate",
    "chromeExecutable",
    "domainExpiryNotifyDays",
    "entryPage",
    "globalpingApiToken",
    "keepDataPeriodDays",
    "nscd",
    "primaryBaseURL",
    "prometheusApiEnabled",
    "searchEngineIndex",
    "serverTimezone",
    "steamAPIKey",
    "tlsExpiryNotifyDays",
    "trustProxy",
];

/// Tables that must be empty before an import (ids are kept, so existing rows would collide).
const TARGET_TABLES: &[&str] = &[
    "monitors",
    "notifications",
    "tags",
    "proxies",
    "docker_hosts",
    "remote_browsers",
    "status_pages",
    "maintenance",
    "heartbeats",
];

/// Tables with a BIGSERIAL id whose sequence is reset after the import.
const SERIAL_TABLES: &[&str] = &[
    "users",
    "api_keys",
    "proxies",
    "docker_hosts",
    "remote_browsers",
    "monitors",
    "notifications",
    "heartbeats",
    "tags",
    "monitor_tags",
    "maintenance",
    "status_pages",
    "status_page_domains",
    "status_page_groups",
    "status_page_group_monitors",
    "incidents",
];

/// Ids imported so far, to drop link rows that point at nothing (old SQLite files ran without foreign keys).
#[derive(Default)]
struct Ids {
    monitors: HashSet<i64>,
    notifications: HashSet<i64>,
    tags: HashSet<i64>,
    proxies: HashSet<i64>,
    docker_hosts: HashSet<i64>,
    remote_browsers: HashSet<i64>,
    status_pages: HashSet<i64>,
    groups: HashSet<i64>,
    maintenance: HashSet<i64>,
}

fn known(set: &HashSet<i64>, id: Option<i64>) -> Option<i64> {
    id.filter(|i| set.contains(i))
}

struct Ctx<'a> {
    src: &'a Source,
    tables: HashSet<String>,
    report: ImportReport,
    ids: Ids,
    auth_secret: Option<String>,
}

impl Ctx<'_> {
    /// All rows of an upstream table; empty (with a warning) when this upstream version has no such table.
    async fn rows(&mut self, table: &str) -> anyhow::Result<Vec<Rec>> {
        if !self.tables.contains(table) {
            self.report
                .warn(format!("Upstream table `{table}` not found, skipped"));
            return Ok(vec![]);
        }
        self.src
            .query(&format!("SELECT * FROM `{table}` ORDER BY 1"), &[])
            .await
            .with_context(|| format!("Reading upstream table `{table}`"))
    }

    /// The row's id; a row without one is skipped with a warning (ids are kept, so NULL cannot be inserted).
    fn row_id(&mut self, table: &str, r: &Rec) -> Option<i64> {
        let id = i(r, "id");
        if id.is_none() {
            self.report
                .warn(format!("A row of upstream `{table}` has no id, skipped"));
        }
        id
    }

    fn orphans(&mut self, table: &str, n: usize) {
        if n > 0 {
            self.report.warn(format!(
                "{n} row(s) of upstream `{table}` reference missing rows, skipped"
            ));
        }
    }
}

/// Import the upstream database at `source` (a SQLite file path, or a `mysql://` / `mariadb://` URL) into
/// `pool`, which must already be migrated and must not contain monitors or other imported data.
pub async fn import_upstream(
    pool: &PgPool,
    source: &str,
    opts: &ImportOptions,
) -> anyhow::Result<ImportReport> {
    let src = Source::open(source).await?;
    let auth_secret = opts
        .auth_secret
        .clone()
        .filter(|s| !s.is_empty())
        .or_else(|| src.db_config_secret());
    let tables = src.tables().await?;
    if !tables.contains("monitor") {
        bail!("{source} is not an upstream database (no `monitor` table)");
    }
    let mut tx = pool.begin().await?;
    for table in TARGET_TABLES {
        let any: bool = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
            "SELECT EXISTS(SELECT 1 FROM {table})"
        )))
        .fetch_one(&mut *tx)
        .await?;
        if any {
            bail!(
                "Refusing to import: this database already has {} (table `{table}` is not empty). \
                 Import into a fresh database.",
                table.replace('_', " ")
            );
        }
    }
    let mut c = Ctx {
        src: &src,
        tables,
        report: ImportReport::default(),
        ids: Ids::default(),
        auth_secret,
    };
    users(&mut c, &mut tx).await?;
    let server_tz = settings(&mut c, &mut tx).await?;
    infra(&mut c, &mut tx).await?;
    tags_notifications(&mut c, &mut tx).await?;
    monitors(&mut c, &mut tx).await?;
    monitor_links(&mut c, &mut tx).await?;
    status_pages(&mut c, &mut tx).await?;
    maintenance(&mut c, &mut tx, &server_tz).await?;
    heartbeats(&mut c, &mut tx).await?;
    stats(&mut c, &mut tx).await?;
    tls_info(&mut c, &mut tx).await?;
    for table in SERIAL_TABLES {
        sqlx::query(sqlx::AssertSqlSafe(format!(
            "SELECT setval(pg_get_serial_sequence('{table}', 'id'), COALESCE(MAX(id), 1), MAX(id) IS NOT NULL) FROM {table}"
        )))
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(c.report)
}

/// An upstream account on its way into `users`.
struct NewUser {
    id: Option<i64>,
    username: String,
    hash: Option<String>,
    active: bool,
    timezone: Option<String>,
    twofa_secret: Option<String>,
    twofa_enabled: bool,
    twofa_last_token: Option<String>,
    /// Upstream ids that refer to this account: `l:<user.id>`, `b:<better_auth_user.id>`.
    aliases: Vec<String>,
}

/// Accounts from the legacy `user` table (bcrypt) and better-auth (scrypt in `better_auth_account`); ruptime-auth
/// verifies both and upgrades them to argon2 at login. A username in both: better-auth wins (it is newer).
/// API keys are imported after the accounts (see `api_keys`).
async fn users(c: &mut Ctx<'_>, tx: &mut Tx<'_>) -> anyhow::Result<()> {
    let existing: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users")
        .fetch_one(&mut **tx)
        .await?;
    if existing > 0 {
        let n = count(c, "better_auth_user")
            .await?
            .max(count(c, "user").await?);
        if n > 0 {
            c.report.warn(format!(
                "ruptime already has user accounts: {n} upstream account(s) and their API keys not imported"
            ));
        }
        return Ok(());
    }

    let mut list: Vec<NewUser> = vec![];
    if c.tables.contains("user") {
        for r in c.rows("user").await? {
            let (Some(id), Some(username)) = (i(&r, "id"), s(&r, "username")) else {
                continue;
            };
            let secret = s(&r, "twofa_secret").filter(|v| !v.is_empty());
            list.push(NewUser {
                id: Some(id),
                username,
                hash: s(&r, "password").filter(|v| !v.is_empty()),
                active: b(&r, "active").unwrap_or(true),
                timezone: s(&r, "timezone").filter(|v| !v.is_empty()),
                twofa_enabled: b(&r, "twofa_status").unwrap_or(false) && secret.is_some(),
                twofa_secret: secret,
                twofa_last_token: s(&r, "twofa_last_token").filter(|v| !v.is_empty()),
                aliases: vec![format!("l:{id}")],
            });
        }
    }
    if c.tables.contains("better_auth_user") {
        better_auth_users(c, &mut list).await?;
    }

    // Ids: legacy ids are kept; better-auth ids (strings) get a numeric one if they are not numeric already.
    let mut used: HashSet<i64> = list.iter().filter_map(|u| u.id).collect();
    for u in list.iter_mut().filter(|u| u.id.is_none()) {
        let id = u.aliases.iter().find_map(|a| {
            a.strip_prefix("b:")
                .and_then(|v| v.parse::<i64>().ok())
                .filter(|v| *v > 0 && !used.contains(v))
        });
        let id = id.unwrap_or_else(|| used.iter().max().copied().unwrap_or(0) + 1);
        used.insert(id);
        u.id = Some(id);
    }

    let mut map: BTreeMap<String, i64> = BTreeMap::new();
    let mut n = 0;
    for u in &list {
        let (Some(id), Some(hash)) = (u.id, &u.hash) else {
            c.report.warn(format!(
                "Upstream user `{}` has no password, not imported",
                u.username
            ));
            continue;
        };
        if hash.starts_with("sha1") {
            c.report.warn(format!(
                "User `{}`: password from upstream 1.x must be reset with `ruptime reset-password`",
                u.username
            ));
        }
        sqlx::query(
            "INSERT INTO users (id, username, password_hash, active, timezone, twofa_secret, twofa_enabled, twofa_last_token) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8)",
        )
        .bind(id)
        .bind(&u.username)
        .bind(hash)
        .bind(u.active)
        .bind(&u.timezone)
        .bind(&u.twofa_secret)
        .bind(u.twofa_enabled)
        .bind(&u.twofa_last_token)
        .execute(&mut **tx)
        .await?;
        for a in &u.aliases {
            map.insert(a.clone(), id);
        }
        n += 1;
    }
    c.report.add("users", n);
    api_keys(c, tx, &map).await
}

/// better-auth accounts merged into `list` (replacing a legacy account with the same username).
async fn better_auth_users(c: &mut Ctx<'_>, list: &mut Vec<NewUser>) -> anyhow::Result<()> {
    let mut passwords = BTreeMap::new();
    if c.tables.contains("better_auth_account") {
        for r in c.rows("better_auth_account").await? {
            if s(&r, "providerId").as_deref() == Some("credential")
                && let (Some(user), Some(pw)) = (s(&r, "userId"), s(&r, "password"))
            {
                passwords.insert(user, pw);
            }
        }
    }
    // Renamed from better_auth_twoFactor by a later upstream migration.
    let mut secrets = BTreeMap::new();
    if let Some(table) = ["better_auth_twofactor", "better_auth_twoFactor"]
        .into_iter()
        .find(|t| c.tables.contains(*t))
    {
        for r in c.rows(table).await? {
            if let (Some(user), Some(secret)) = (s(&r, "userId"), s(&r, "secret")) {
                secrets.insert(user, secret);
            }
        }
    }
    let mut no_secret = 0;
    for r in c.rows("better_auth_user").await? {
        let Some(ba_id) = s(&r, "id") else { continue };
        let Some(username) = s(&r, "username")
            .filter(|v| !v.is_empty())
            .or_else(|| s(&r, "name"))
        else {
            continue;
        };
        let mut twofa_secret = None;
        let ba_twofa = b(&r, "twoFactorEnabled") == Some(true);
        if ba_twofa && let Some(enc) = secrets.get(&ba_id) {
            match &c.auth_secret {
                None => no_secret += 1,
                Some(key) => match better_auth_decrypt(key, enc) {
                    Ok(plain) => twofa_secret = Some(base32(plain.as_bytes())),
                    Err(e) => c.report.warn(format!(
                        "User `{username}`: 2FA secret not decrypted ({e:#}), imported with 2FA disabled"
                    )),
                },
            }
        }
        let mut user = NewUser {
            id: None,
            username,
            hash: passwords.remove(&ba_id),
            active: b(&r, "banned") != Some(true),
            timezone: None,
            twofa_enabled: twofa_secret.is_some(),
            twofa_secret,
            twofa_last_token: None,
            aliases: vec![],
        };
        // Same username in the legacy table (not yet migrated by upstream at login): keep its id, timezone,
        // its bcrypt hash when better-auth has no password, and its 2FA when better-auth 2FA is off.
        if let Some(old) = list
            .iter()
            .position(|u| u.username == user.username)
            .map(|p| list.remove(p))
        {
            user.id = old.id;
            user.timezone = old.timezone;
            user.aliases = old.aliases;
            user.hash = user.hash.or(old.hash);
            if !ba_twofa {
                user.twofa_secret = old.twofa_secret;
                user.twofa_enabled = old.twofa_enabled;
                user.twofa_last_token = old.twofa_last_token;
            }
        }
        user.aliases.push(format!("b:{ba_id}"));
        list.push(user);
    }
    if no_secret > 0 {
        c.report.warn(format!(
            "{no_secret} user(s) imported with 2FA disabled: pass the upstream auth secret (--auth-secret, env UPTIME_KUMA_AUTH_SECRET or authSecret in db-config.json) to keep 2FA"
        ));
    }
    Ok(())
}

/// Prefix ruptime-auth gives better-auth key hashes (`ruptime_auth::BETTER_AUTH_KEY_PREFIX`; the test checks
/// they match, ruptime-auth is not a dependency of this crate).
const BETTER_AUTH_KEY_PREFIX: &str = "ba-sha256:";

/// API keys, both verified by ruptime-auth:
/// - legacy `api_key` rows keep their id, so `uk<id>_<secret>` keys keep working (bcrypt). Upstream 3.x
///   recreated `api_key.user_id` empty; such keys go to the first imported user.
/// - `better_auth_apikey` stores base64url(sha256(key)) (default hasher, upstream does not disable it); those
///   rows get new ids after the legacy ones.
async fn api_keys(
    c: &mut Ctx<'_>,
    tx: &mut Tx<'_>,
    users: &BTreeMap<String, i64>,
) -> anyhow::Result<()> {
    let mut n = 0;
    let mut lost = 0;
    if c.tables.contains("api_key") {
        let first = users.values().min().copied();
        for r in c.rows("api_key").await? {
            // Only an ownerless key (3.x emptied the column) goes to the first user; a key of an account that
            // was not imported must not authenticate as someone else.
            let owner = match s(&r, "user_id").filter(|u| !u.is_empty()) {
                None => first,
                Some(u) => users
                    .get(&format!("b:{u}"))
                    .or_else(|| users.get(&format!("l:{u}")))
                    .copied(),
            };
            let Some(id) = c.row_id("api_key", &r) else {
                continue;
            };
            let (Some(user), Some(hash)) = (owner, s(&r, "key")) else {
                lost += 1;
                continue;
            };
            sqlx::query(
                "INSERT INTO api_keys (id, user_id, name, key_hash, active, expires, created_date)                  VALUES ($1,$2,$3,$4,$5,$6,COALESCE($7, now()))",
            )
            .bind(id)
            .bind(user)
            .bind(s(&r, "name").unwrap_or_default())
            .bind(hash)
            .bind(b(&r, "active").unwrap_or(true))
            .bind(t(&r, "expires"))
            .bind(t(&r, "created_date"))
            .execute(&mut **tx)
            .await?;
            n += 1;
        }
    }
    if c.tables.contains("better_auth_apikey") {
        // New ids continue after the legacy ones just inserted.
        sqlx::query(
            "SELECT setval(pg_get_serial_sequence('api_keys', 'id'), COALESCE(MAX(id), 1), MAX(id) IS NOT NULL) FROM api_keys",
        )
        .execute(&mut **tx)
        .await?;
        for r in c.rows("better_auth_apikey").await? {
            // `referenceId` since better-auth 1.6, `userId` before.
            let owner = s(&r, "referenceId")
                .or_else(|| s(&r, "userId"))
                .and_then(|u| users.get(&format!("b:{u}")).copied());
            let (Some(user), Some(key)) = (owner, s(&r, "key").filter(|k| !k.is_empty())) else {
                lost += 1;
                continue;
            };
            sqlx::query(
                "INSERT INTO api_keys (user_id, name, key_hash, active, expires, created_date)                  VALUES ($1,$2,$3,$4,$5,COALESCE($6, now()))",
            )
            .bind(user)
            .bind(s(&r, "name").unwrap_or_default())
            .bind(format!("{BETTER_AUTH_KEY_PREFIX}{key}"))
            .bind(b(&r, "enabled").unwrap_or(true))
            .bind(t(&r, "expiresAt"))
            .bind(t(&r, "createdAt"))
            .execute(&mut **tx)
            .await?;
            n += 1;
        }
    }
    if lost > 0 {
        c.report.warn(format!(
            "{lost} upstream API key(s) not imported (their user account was not imported)"
        ));
    }
    c.report.add("api_keys", n);
    Ok(())
}

/// better-auth `symmetricDecrypt` (better-auth 1.7 src/crypto): hex of 24-byte nonce + XChaCha20-Poly1305
/// ciphertext, key = SHA-256 of the secret, optionally wrapped in a `$ba$<version>$` envelope.
fn better_auth_decrypt(secret: &str, data: &str) -> anyhow::Result<String> {
    use chacha20poly1305::aead::{Aead, KeyInit};
    use chacha20poly1305::{XChaCha20Poly1305, XNonce};
    use sha2::Digest;

    let hex = match data.strip_prefix("$ba$") {
        Some(rest) => {
            rest.split_once('$')
                .ok_or_else(|| anyhow::anyhow!("malformed envelope"))?
                .1
        }
        None => data,
    };
    let bytes = from_hex(hex.trim()).ok_or_else(|| anyhow::anyhow!("not hex"))?;
    if bytes.len() < 24 + 16 {
        bail!("too short");
    }
    let key = sha2::Sha256::digest(secret.as_bytes());
    let cipher =
        XChaCha20Poly1305::new_from_slice(&key).map_err(|_| anyhow::anyhow!("bad key length"))?;
    let (nonce, ciphertext) = bytes.split_at(24);
    let nonce = XNonce::try_from(nonce).map_err(|_| anyhow::anyhow!("bad nonce"))?;
    let plain = cipher
        .decrypt(&nonce, ciphertext)
        .map_err(|_| anyhow::anyhow!("wrong auth secret"))?;
    Ok(String::from_utf8(plain)?)
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// RFC 4648 base32 without padding: better-auth uses the secret's UTF-8 bytes as the TOTP key (its otpauth
/// URI base32-encodes them), ruptime stores the base32 form.
fn base32(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";
    let mut out = String::with_capacity(bytes.len() * 8 / 5 + 1);
    let (mut buf, mut bits) = (0u32, 0u32);
    for &byte in bytes {
        buf = (buf << 8) | u32::from(byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(char::from(ALPHABET[((buf >> bits) & 31) as usize]));
        }
        buf &= (1 << bits) - 1;
    }
    if bits > 0 {
        out.push(char::from(ALPHABET[((buf << (5 - bits)) & 31) as usize]));
    }
    out
}

async fn count(c: &Ctx<'_>, table: &str) -> anyhow::Result<i64> {
    if !c.tables.contains(table) {
        return Ok(0);
    }
    let rows = c
        .src
        .query(&format!("SELECT COUNT(*) AS n FROM `{table}`"), &[])
        .await?;
    Ok(rows.first().and_then(|r| i(r, "n")).unwrap_or(0))
}

/// Known settings; returns the server timezone (for maintenance windows set to "same as server").
async fn settings(c: &mut Ctx<'_>, tx: &mut Tx<'_>) -> anyhow::Result<String> {
    let mut tz = "UTC".to_string();
    let mut n = 0;
    for r in c.rows("setting").await? {
        let Some(key) = s(&r, "key") else { continue };
        if key == "disableAuth" && b(&r, "value") == Some(true) {
            c.report.warn(
                "Setting disableAuth not imported: authentication stays on until an admin exists",
            );
        }
        if !SETTING_KEYS.contains(&key.as_str()) {
            continue;
        }
        let value = match r.get("value") {
            None | Some(Value::Null) => continue,
            Some(Value::String(v)) => {
                serde_json::from_str(v).unwrap_or_else(|_| Value::String(v.clone()))
            }
            Some(v) => v.clone(),
        };
        if value.is_null() {
            continue;
        }
        if key == "serverTimezone"
            && let Some(v) = value.as_str().filter(|v| !v.is_empty())
        {
            tz = v.to_string();
        }
        sqlx::query(
            "INSERT INTO settings (key, value) VALUES ($1, $2) ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value",
        )
        .bind(&key)
        .bind(&value)
        .execute(&mut **tx)
        .await?;
        n += 1;
    }
    c.report.add("settings", n);
    Ok(tz)
}

async fn infra(c: &mut Ctx<'_>, tx: &mut Tx<'_>) -> anyhow::Result<()> {
    for r in c.rows("proxy").await? {
        let Some(id) = c.row_id("proxy", &r) else {
            continue;
        };
        sqlx::query(
            "INSERT INTO proxies (id, protocol, host, port, auth, username, password, is_default, active, created_at) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,COALESCE($10, now()))",
        )
        .bind(id)
        .bind(s(&r, "protocol").unwrap_or_default())
        .bind(s(&r, "host").unwrap_or_default())
        .bind(i32_(&r, "port").unwrap_or(0))
        .bind(b(&r, "auth").unwrap_or(false))
        .bind(s(&r, "username"))
        .bind(s(&r, "password"))
        .bind(b(&r, "default").unwrap_or(false))
        .bind(b(&r, "active").unwrap_or(true))
        .bind(t(&r, "created_date"))
        .execute(&mut **tx)
        .await?;
        c.ids.proxies.insert(id);
    }
    c.report.add("proxies", c.ids.proxies.len() as u64);

    for r in c.rows("docker_host").await? {
        let Some(id) = c.row_id("docker_host", &r) else {
            continue;
        };
        sqlx::query(
            "INSERT INTO docker_hosts (id, name, docker_type, docker_daemon) VALUES ($1,$2,$3,$4)",
        )
        .bind(id)
        .bind(s(&r, "name").unwrap_or_default())
        .bind(s(&r, "docker_type").unwrap_or_default())
        .bind(s(&r, "docker_daemon").unwrap_or_default())
        .execute(&mut **tx)
        .await?;
        c.ids.docker_hosts.insert(id);
    }
    c.report
        .add("docker_hosts", c.ids.docker_hosts.len() as u64);

    for r in c.rows("remote_browser").await? {
        let Some(id) = c.row_id("remote_browser", &r) else {
            continue;
        };
        sqlx::query("INSERT INTO remote_browsers (id, name, url) VALUES ($1,$2,$3)")
            .bind(id)
            .bind(s(&r, "name").unwrap_or_default())
            .bind(s(&r, "url").unwrap_or_default())
            .execute(&mut **tx)
            .await?;
        c.ids.remote_browsers.insert(id);
    }
    if !c.ids.remote_browsers.is_empty() {
        c.report.warn(
            "Remote browsers imported as they are: ruptime needs Chrome DevTools (CDP) endpoints, not Playwright servers",
        );
    }
    c.report
        .add("remote_browsers", c.ids.remote_browsers.len() as u64);
    Ok(())
}

async fn tags_notifications(c: &mut Ctx<'_>, tx: &mut Tx<'_>) -> anyhow::Result<()> {
    for r in c.rows("tag").await? {
        let Some(id) = c.row_id("tag", &r) else {
            continue;
        };
        sqlx::query(
            "INSERT INTO tags (id, name, color, created_at) VALUES ($1,$2,$3,COALESCE($4, now()))",
        )
        .bind(id)
        .bind(s(&r, "name").unwrap_or_default())
        .bind(s(&r, "color").unwrap_or_default())
        .bind(t(&r, "created_date"))
        .execute(&mut **tx)
        .await?;
        c.ids.tags.insert(id);
    }
    c.report.add("tags", c.ids.tags.len() as u64);

    for r in c.rows("notification").await? {
        let Some(id) = c.row_id("notification", &r) else {
            continue;
        };
        let mut config = match j(&r, "config") {
            Some(Value::Object(m)) => m,
            _ => Map::new(),
        };
        let provider = config
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if provider.is_empty() {
            c.report
                .warn(format!("Notification {id} has no provider type, skipped"));
            continue;
        }
        // Row-level fields that upstream also keeps inside the config blob.
        for k in [
            "id",
            "name",
            "type",
            "isDefault",
            "applyExisting",
            "active",
            "userId",
        ] {
            config.remove(k);
        }
        sqlx::query(
            "INSERT INTO notifications (id, name, provider, config, active, is_default) VALUES ($1,$2,$3,$4,$5,$6)",
        )
        .bind(id)
        .bind(s(&r, "name").unwrap_or_default())
        .bind(&provider)
        .bind(Value::Object(config))
        .bind(b(&r, "active").unwrap_or(true))
        .bind(b(&r, "is_default").unwrap_or(false))
        .execute(&mut **tx)
        .await?;
        c.ids.notifications.insert(id);
    }
    c.report
        .add("notifications", c.ids.notifications.len() as u64);
    Ok(())
}

/// Type-specific columns -> `config`, merged over upstream's own `config` JSON column (3.x).
fn monitor_config(r: &Rec) -> Map<String, Value> {
    let mut config = match j(r, "config") {
        Some(Value::Object(m)) => m,
        _ => Map::new(),
    };
    // Before upstream 3.x moved it into `config`.
    if let Some(name) = s(r, "system_service_name") {
        config
            .entry("systemServiceName")
            .or_insert(Value::String(name));
    }
    for key in CONFIG_KEYS {
        let col = snake(key);
        let v = if BOOL_KEYS.contains(key) {
            b(r, &col).map(Value::Bool)
        } else if JSON_KEYS.contains(key) {
            j(r, &col)
        } else {
            r.get(&col).filter(|v| !v.is_null()).cloned()
        };
        if let Some(v) = v {
            config.insert((*key).to_string(), v);
        }
    }
    config
}

async fn monitors(c: &mut Ctx<'_>, tx: &mut Tx<'_>) -> anyhow::Result<()> {
    let rows = c.rows("monitor").await?;
    let mut parents = vec![];
    for r in &rows {
        let Some(id) = c.row_id("monitor", r) else {
            continue;
        };
        let accepted = match j(r, "accepted_statuscodes_json") {
            Some(Value::Array(a)) => Value::Array(a),
            _ => json!(["200-299"]),
        };
        let conditions = match j(r, "conditions") {
            Some(v @ Value::Array(_)) => v,
            _ => json!([]),
        };
        let interval = i32_(r, "interval").unwrap_or(60);
        sqlx::query(
            "INSERT INTO monitors (id, name, description, type, active, interval, retry_interval, resend_interval, \
             max_retries, timeout, upside_down, url, hostname, port, weight, proxy_id, docker_host_id, \
             remote_browser_id, push_token, accepted_statuscodes, ignore_tls, expiry_notification, conditions, \
             config, created_at) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,$19,$20,$21,$22,$23,$24,COALESCE($25, now()))",
        )
        .bind(id)
        .bind(s(r, "name").unwrap_or_default())
        .bind(s(r, "description"))
        .bind(s(r, "type").unwrap_or_else(|| "http".into()))
        .bind(b(r, "active").unwrap_or(true))
        .bind(interval)
        .bind(i32_(r, "retry_interval").unwrap_or(interval))
        .bind(i32_(r, "resend_interval").unwrap_or(0))
        .bind(i32_(r, "maxretries").unwrap_or(0))
        .bind(f(r, "timeout").filter(|t| *t > 0.0).unwrap_or(48.0))
        .bind(b(r, "upside_down").unwrap_or(false))
        .bind(s(r, "url"))
        .bind(s(r, "hostname"))
        .bind(i32_(r, "port"))
        .bind(i32_(r, "weight").unwrap_or(2000))
        .bind(known(&c.ids.proxies, i(r, "proxy_id")))
        .bind(known(&c.ids.docker_hosts, i(r, "docker_host")))
        .bind(known(&c.ids.remote_browsers, i(r, "remote_browser")))
        .bind(s(r, "push_token").filter(|t| !t.is_empty()))
        .bind(accepted)
        .bind(b(r, "ignore_tls").unwrap_or(false))
        .bind(b(r, "expiry_notification").unwrap_or(false))
        .bind(conditions)
        .bind(Value::Object(monitor_config(r)))
        .bind(t(r, "created_date"))
        .execute(&mut **tx)
        .await?;
        c.ids.monitors.insert(id);
        if let Some(p) = i(r, "parent") {
            parents.push((id, p));
        }
    }
    // Parents once every monitor exists.
    let mut lost = 0;
    for (id, parent) in parents {
        if !c.ids.monitors.contains(&parent) || parent == id {
            lost += 1;
            continue;
        }
        sqlx::query("UPDATE monitors SET parent_id = $1 WHERE id = $2")
            .bind(parent)
            .bind(id)
            .execute(&mut **tx)
            .await?;
    }
    c.orphans("monitor (parent)", lost);
    c.report.add("monitors", c.ids.monitors.len() as u64);
    Ok(())
}

async fn monitor_links(c: &mut Ctx<'_>, tx: &mut Tx<'_>) -> anyhow::Result<()> {
    let (mut n, mut lost) = (0, 0);
    for r in c.rows("monitor_tag").await? {
        let Some(id) = c.row_id("monitor_tag", &r) else {
            continue;
        };
        let (Some(m), Some(tag)) = (
            known(&c.ids.monitors, i(&r, "monitor_id")),
            known(&c.ids.tags, i(&r, "tag_id")),
        ) else {
            lost += 1;
            continue;
        };
        sqlx::query(
            "INSERT INTO monitor_tags (id, monitor_id, tag_id, value) VALUES ($1,$2,$3,$4)",
        )
        .bind(id)
        .bind(m)
        .bind(tag)
        .bind(s(&r, "value").unwrap_or_default())
        .execute(&mut **tx)
        .await?;
        n += 1;
    }
    c.orphans("monitor_tag", lost);
    c.report.add("monitor_tags", n);

    let (mut n, mut lost) = (0, 0);
    for r in c.rows("monitor_notification").await? {
        let (Some(m), Some(nt)) = (
            known(&c.ids.monitors, i(&r, "monitor_id")),
            known(&c.ids.notifications, i(&r, "notification_id")),
        ) else {
            lost += 1;
            continue;
        };
        n += sqlx::query(
            "INSERT INTO monitor_notifications (monitor_id, notification_id) VALUES ($1,$2) ON CONFLICT DO NOTHING",
        )
        .bind(m)
        .bind(nt)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    }
    c.orphans("monitor_notification", lost);
    c.report.add("monitor_notifications", n);
    Ok(())
}

/// Upstream logos are files (`/upload/logoN.png` next to kuma.db); ruptime stores them inline as data URLs.
fn status_page_icon(c: &mut Ctx<'_>, slug: &str, icon: Option<String>) -> Option<String> {
    let icon = icon.filter(|i| !i.is_empty() && i != "/icon.svg")?;
    if !icon.starts_with("/upload/") {
        return Some(icon);
    }
    let file = Path::new(&icon).file_name()?;
    if let Source::Sqlite(_, dir) = c.src
        && let Ok(bytes) = std::fs::read(dir.join("upload").join(file))
        && bytes.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        return Some(format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        ));
    }
    c.report.warn(format!(
        "Status page `{slug}`: logo {icon} not found next to the database, upload it again"
    ));
    None
}

async fn status_pages(c: &mut Ctx<'_>, tx: &mut Tx<'_>) -> anyhow::Result<()> {
    for r in c.rows("status_page").await? {
        let Some(id) = c.row_id("status_page", &r) else {
            continue;
        };
        let slug = s(&r, "slug").unwrap_or_default();
        let icon = status_page_icon(c, &slug, s(&r, "icon"));
        // Upstream before generalized analytics: google_analytics_tag_id only.
        let analytics_id = s(&r, "analytics_id")
            .or_else(|| s(&r, "google_analytics_tag_id"))
            .filter(|v| !v.is_empty());
        let analytics_type = s(&r, "analytics_type")
            .filter(|v| !v.is_empty())
            .or_else(|| analytics_id.as_ref().map(|_| "google".to_string()));
        sqlx::query(
            "INSERT INTO status_pages (id, slug, title, description, icon, theme, published, show_tags, \
             show_powered_by, show_certificate_expiry, footer_text, custom_css, analytics_id, analytics_type, \
             analytics_script_url, auto_refresh_interval, rss_title, show_only_last_heartbeat, created_at, modified_at) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17,$18,COALESCE($19, now()),COALESCE($20, now()))",
        )
        .bind(id)
        .bind(&slug)
        .bind(s(&r, "title").unwrap_or_default())
        .bind(s(&r, "description"))
        .bind(icon)
        .bind(s(&r, "theme").unwrap_or_else(|| "auto".into()))
        .bind(b(&r, "published").unwrap_or(true))
        .bind(b(&r, "show_tags").unwrap_or(false))
        .bind(b(&r, "show_powered_by").unwrap_or(true))
        .bind(b(&r, "show_certificate_expiry").unwrap_or(false))
        .bind(s(&r, "footer_text"))
        .bind(s(&r, "custom_css"))
        .bind(analytics_id)
        .bind(analytics_type)
        .bind(s(&r, "analytics_script_url"))
        .bind(i32_(&r, "auto_refresh_interval").unwrap_or(300))
        .bind(s(&r, "rss_title"))
        .bind(b(&r, "show_only_last_heartbeat").unwrap_or(false))
        .bind(t(&r, "created_date"))
        .bind(t(&r, "modified_date"))
        .execute(&mut **tx)
        .await?;
        c.ids.status_pages.insert(id);
    }
    c.report
        .add("status_pages", c.ids.status_pages.len() as u64);

    let (mut n, mut lost) = (0, 0);
    for r in c.rows("status_page_cname").await? {
        let Some(id) = c.row_id("status_page_cname", &r) else {
            continue;
        };
        let (Some(page), Some(domain)) = (
            known(&c.ids.status_pages, i(&r, "status_page_id")),
            s(&r, "domain"),
        ) else {
            lost += 1;
            continue;
        };
        n += sqlx::query(
            "INSERT INTO status_page_domains (id, status_page_id, domain) VALUES ($1,$2,$3) ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .bind(page)
        .bind(domain)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    }
    c.orphans("status_page_cname", lost);
    c.report.add("status_page_domains", n);

    let mut lost = 0;
    for r in c.rows("group").await? {
        let Some(id) = c.row_id("group", &r) else {
            continue;
        };
        let Some(page) = known(&c.ids.status_pages, i(&r, "status_page_id")) else {
            lost += 1;
            continue;
        };
        sqlx::query(
            "INSERT INTO status_page_groups (id, status_page_id, name, weight, public) VALUES ($1,$2,$3,$4,$5)",
        )
        .bind(id)
        .bind(page)
        .bind(s(&r, "name").unwrap_or_default())
        .bind(i32_(&r, "weight").unwrap_or(0))
        .bind(b(&r, "public").unwrap_or(true))
        .execute(&mut **tx)
        .await?;
        c.ids.groups.insert(id);
    }
    c.orphans("group", lost);
    c.report
        .add("status_page_groups", c.ids.groups.len() as u64);

    let (mut n, mut lost) = (0, 0);
    for r in c.rows("monitor_group").await? {
        let Some(id) = c.row_id("monitor_group", &r) else {
            continue;
        };
        let (Some(g), Some(m)) = (
            known(&c.ids.groups, i(&r, "group_id")),
            known(&c.ids.monitors, i(&r, "monitor_id")),
        ) else {
            lost += 1;
            continue;
        };
        sqlx::query(
            "INSERT INTO status_page_group_monitors (id, group_id, monitor_id, weight, send_url, custom_url) \
             VALUES ($1,$2,$3,$4,$5,$6)",
        )
        .bind(id)
        .bind(g)
        .bind(m)
        .bind(i32_(&r, "weight").unwrap_or(0))
        .bind(b(&r, "send_url").unwrap_or(false))
        .bind(s(&r, "custom_url").filter(|u| !u.is_empty()))
        .execute(&mut **tx)
        .await?;
        n += 1;
    }
    c.orphans("monitor_group", lost);
    c.report.add("status_page_group_monitors", n);

    let (mut n, mut lost) = (0, 0);
    for r in c.rows("incident").await? {
        let Some(id) = c.row_id("incident", &r) else {
            continue;
        };
        let Some(page) = known(&c.ids.status_pages, i(&r, "status_page_id")) else {
            lost += 1;
            continue;
        };
        let pin = b(&r, "pin").unwrap_or(true);
        // Upstream "unpin" is ruptime's "resolve" (which also unpins).
        sqlx::query(
            "INSERT INTO incidents (id, status_page_id, title, content, style, pin, resolved, created_date, last_updated_date) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,COALESCE($8, now()),$9)",
        )
        .bind(id)
        .bind(page)
        .bind(s(&r, "title").unwrap_or_default())
        .bind(s(&r, "content").unwrap_or_default())
        .bind(s(&r, "style").unwrap_or_else(|| "primary".into()))
        .bind(pin)
        .bind(!pin)
        .bind(t(&r, "created_date"))
        .bind(t(&r, "last_updated_date"))
        .execute(&mut **tx)
        .await?;
        n += 1;
    }
    c.orphans("incident", lost);
    c.report.add("incidents", n);
    Ok(())
}

/// Upstream stores maintenance dates as wall-clock text in the maintenance timezone; ruptime stores instants.
fn wall_clock(r: &Rec, k: &str, tz: &str) -> Option<DateTime<Utc>> {
    let v = s(r, k)?;
    let local = naive(&v)?;
    let tz: chrono_tz::Tz = tz.parse().unwrap_or(chrono_tz::UTC);
    tz.from_local_datetime(&local)
        .earliest()
        .map(|t| t.to_utc())
}

/// "HH:MM[:SS]" -> "HH:MM".
fn hhmm(r: &Rec, k: &str) -> Option<String> {
    s(r, k).map(|v| v.chars().take(5).collect())
}

async fn maintenance(c: &mut Ctx<'_>, tx: &mut Tx<'_>, server_tz: &str) -> anyhow::Result<()> {
    for r in c.rows("maintenance").await? {
        let Some(id) = c.row_id("maintenance", &r) else {
            continue;
        };
        let timezone = s(&r, "timezone").filter(|v| !v.is_empty());
        let tz = match timezone.as_deref() {
            None | Some("SAME_AS_SERVER") => server_tz,
            Some(tz) => tz,
        };
        // Upstream Sunday is 0, ruptime's is 7.
        let weekdays: Vec<i64> = match j(&r, "weekdays") {
            Some(Value::Array(a)) => a
                .iter()
                .filter_map(Value::as_i64)
                .map(|d| if d == 0 { 7 } else { d })
                .collect(),
            _ => vec![],
        };
        let days = match j(&r, "days_of_month") {
            Some(v @ Value::Array(_)) => v,
            _ => json!([]),
        };
        let strategy = s(&r, "strategy").unwrap_or_else(|| "manual".into());
        // Upstream duration is seconds (cron strategy), ruptime's minutes.
        let duration = i(&r, "duration")
            .filter(|_| strategy == "cron")
            .and_then(|d| i32::try_from(d.div_euclid(60)).ok());
        sqlx::query(
            "INSERT INTO maintenance (id, title, description, strategy, active, start_date, end_date, start_time, \
             end_time, weekdays, days_of_month, interval_day, cron, duration, timezone) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)",
        )
        .bind(id)
        .bind(s(&r, "title").unwrap_or_default())
        .bind(s(&r, "description").unwrap_or_default())
        .bind(&strategy)
        .bind(b(&r, "active").unwrap_or(true))
        .bind(wall_clock(&r, "start_date", tz))
        .bind(wall_clock(&r, "end_date", tz))
        .bind(hhmm(&r, "start_time"))
        .bind(hhmm(&r, "end_time"))
        .bind(json!(weekdays))
        .bind(days)
        .bind(i32_(&r, "interval_day"))
        .bind(s(&r, "cron").filter(|v| !v.is_empty()))
        .bind(duration)
        .bind(timezone)
        .execute(&mut **tx)
        .await?;
        c.ids.maintenance.insert(id);
    }
    c.report.add("maintenance", c.ids.maintenance.len() as u64);

    let (mut n, mut lost) = (0, 0);
    for r in c.rows("monitor_maintenance").await? {
        let (Some(m), Some(mt)) = (
            known(&c.ids.monitors, i(&r, "monitor_id")),
            known(&c.ids.maintenance, i(&r, "maintenance_id")),
        ) else {
            lost += 1;
            continue;
        };
        n += sqlx::query(
            "INSERT INTO monitor_maintenance (monitor_id, maintenance_id) VALUES ($1,$2) ON CONFLICT DO NOTHING",
        )
        .bind(m)
        .bind(mt)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    }
    c.orphans("monitor_maintenance", lost);
    c.report.add("monitor_maintenance", n);

    let (mut n, mut lost) = (0, 0);
    for r in c.rows("maintenance_status_page").await? {
        let (Some(p), Some(mt)) = (
            known(&c.ids.status_pages, i(&r, "status_page_id")),
            known(&c.ids.maintenance, i(&r, "maintenance_id")),
        ) else {
            lost += 1;
            continue;
        };
        n += sqlx::query(
            "INSERT INTO maintenance_status_pages (status_page_id, maintenance_id) VALUES ($1,$2) ON CONFLICT DO NOTHING",
        )
        .bind(p)
        .bind(mt)
        .execute(&mut **tx)
        .await?
        .rows_affected();
    }
    c.orphans("maintenance_status_page", lost);
    c.report.add("maintenance_status_pages", n);
    Ok(())
}

/// Rows per multi-row INSERT (stays far below Postgres' 65535 bind parameters).
const CHUNK: usize = 1000;

/// The 24 hours before the newest upstream heartbeat (so a copy of a stopped instance still brings its
/// recent history), plus every important beat (the event list). Saved responses are brotli-compressed
/// upstream and are not imported.
async fn heartbeats(c: &mut Ctx<'_>, tx: &mut Tx<'_>) -> anyhow::Result<()> {
    if !c.tables.contains("heartbeat") {
        c.report
            .warn("Upstream table `heartbeat` not found, skipped");
        return Ok(());
    }
    let newest = c
        .src
        .query("SELECT MAX(time) AS t FROM heartbeat", &[])
        .await?
        .first()
        .and_then(|r| t(r, "t"));
    let Some(newest) = newest else {
        return Ok(());
    };
    let cutoff = (newest - chrono::Duration::hours(24))
        .format("%Y-%m-%d %H:%M:%S")
        .to_string();
    let rows = c
        .src
        .query(
            "SELECT * FROM heartbeat WHERE time >= ? OR important = 1 ORDER BY id",
            &[cutoff],
        )
        .await
        .context("Reading upstream table `heartbeat`")?;
    let (rows, no_id): (Vec<Rec>, Vec<Rec>) = rows.into_iter().partition(|r| i(r, "id").is_some());
    for r in &no_id {
        c.row_id("heartbeat", r);
    }
    let total = rows.len();
    let rows: Vec<Rec> = rows
        .into_iter()
        .filter(|r| known(&c.ids.monitors, i(r, "monitor_id")).is_some() && t(r, "time").is_some())
        .collect();
    c.orphans("heartbeat", total - rows.len());
    for chunk in rows.chunks(CHUNK) {
        let mut q = QueryBuilder::<Postgres>::new(
            "INSERT INTO heartbeats (id, monitor_id, status, msg, time, ping, duration, important, retries, down_count) ",
        );
        q.push_values(chunk, |mut row, r| {
            row.push_bind(i(r, "id"))
                .push_bind(i(r, "monitor_id"))
                .push_bind(
                    i(r, "status")
                        .and_then(|v| i16::try_from(v).ok())
                        .unwrap_or(0),
                )
                .push_bind(s(r, "msg").unwrap_or_default())
                .push_bind(t(r, "time"))
                .push_bind(f(r, "ping"))
                .push_bind(i32_(r, "duration").unwrap_or(0))
                .push_bind(b(r, "important").unwrap_or(false))
                .push_bind(i32_(r, "retries").unwrap_or(0))
                .push_bind(i32_(r, "down_count").unwrap_or(0));
        });
        q.build().execute(&mut **tx).await?;
    }
    c.report.add("heartbeats", rows.len() as u64);
    Ok(())
}

async fn stats(c: &mut Ctx<'_>, tx: &mut Tx<'_>) -> anyhow::Result<()> {
    for (from, to) in [
        ("stat_minutely", "stat_minutely"),
        ("stat_hourly", "stat_hourly"),
        ("stat_daily", "stat_daily"),
    ] {
        let rows = c.rows(from).await?;
        let total = rows.len();
        let rows: Vec<Rec> = rows
            .into_iter()
            .filter(|r| {
                known(&c.ids.monitors, i(r, "monitor_id")).is_some() && i(r, "timestamp").is_some()
            })
            .collect();
        c.orphans(from, total - rows.len());
        let mut n = 0;
        for chunk in rows.chunks(CHUNK) {
            let mut q = QueryBuilder::<Postgres>::new(format!(
                "INSERT INTO {to} (monitor_id, timestamp, up, down, ping, ping_min, ping_max, extras) "
            ));
            q.push_values(chunk, |mut row, r| {
                row.push_bind(i(r, "monitor_id"))
                    .push_bind(i(r, "timestamp"))
                    .push_bind(i32_(r, "up").unwrap_or(0))
                    .push_bind(i32_(r, "down").unwrap_or(0))
                    .push_bind(f(r, "ping"))
                    .push_bind(f(r, "ping_min"))
                    .push_bind(f(r, "ping_max"))
                    .push_bind(j(r, "extras"));
            });
            q.push(" ON CONFLICT DO NOTHING");
            n += q.build().execute(&mut **tx).await?.rows_affected();
        }
        c.report.add(to, n);
    }
    Ok(())
}

/// Node's `cert.subject` object -> "CN=example.com, O=Org".
fn dn(v: &Value) -> Option<String> {
    match v {
        Value::Object(m) => Some(
            m.iter()
                .map(|(k, v)| match v {
                    Value::String(s) => format!("{k}={s}"),
                    other => format!("{k}={other}"),
                })
                .collect::<Vec<_>>()
                .join(", "),
        ),
        Value::String(s) => Some(s.clone()),
        _ => None,
    }
}

/// Node's `validTo` text, e.g. "Jan  1 00:00:00 2027 GMT".
fn cert_time(v: &Value) -> Option<DateTime<Utc>> {
    let text = v.as_str()?.split_whitespace().collect::<Vec<_>>().join(" ");
    NaiveDateTime::parse_from_str(&text, "%b %d %H:%M:%S %Y GMT")
        .ok()
        .map(|t| t.and_utc())
        .or_else(|| parse_time(v))
}

/// One upstream `certInfo` level -> ruptime `CertInfo` JSON.
fn cert_json(v: &Value) -> Value {
    let sans: Vec<String> = v
        .get("subjectaltname")
        .and_then(Value::as_str)
        .map(|s| {
            s.split(',')
                .map(|n| n.trim().trim_start_matches("DNS:").to_string())
                .filter(|n| !n.is_empty())
                .collect()
        })
        .unwrap_or_default();
    json!({
        "subject": v.get("subject").and_then(dn),
        "issuer": v.get("issuer").and_then(dn),
        "valid_from": v.get("validFrom").and_then(cert_time),
        "valid_to": v.get("validTo").and_then(cert_time),
        "days_remaining": v.get("daysRemaining").and_then(Value::as_i64),
        "fingerprint256": v.get("fingerprint256").and_then(Value::as_str),
        "cert_type": v.get("certType").and_then(Value::as_str).unwrap_or_default(),
        "subject_alt_names": sans,
    })
}

async fn tls_info(c: &mut Ctx<'_>, tx: &mut Tx<'_>) -> anyhow::Result<()> {
    let (mut n, mut lost) = (0, 0);
    for r in c.rows("monitor_tls_info").await? {
        let (Some(m), Some(info)) = (
            known(&c.ids.monitors, i(&r, "monitor_id")),
            j(&r, "info_json"),
        ) else {
            lost += 1;
            continue;
        };
        let Some(leaf) = info.get("certInfo").filter(|v| v.is_object()) else {
            continue;
        };
        // Leaf first, following issuerCertificate up to a self-signed root.
        let mut chain = vec![];
        let mut seen = HashSet::new();
        let mut cur = Some(leaf);
        while let Some(cert) = cur {
            let fp = cert.get("fingerprint256").and_then(Value::as_str);
            if chain.len() >= 10 || fp.is_some_and(|fp| !seen.insert(fp.to_string())) {
                break;
            }
            chain.push(cert_json(cert));
            cur = cert.get("issuerCertificate").filter(|v| v.is_object());
        }
        let first = cert_json(leaf);
        n += sqlx::query(
            "INSERT INTO monitor_tls_info (monitor_id, valid, valid_to, days_remaining, subject, issuer, fingerprint256, chain) \
             VALUES ($1,$2,$3,$4,$5,$6,$7,$8) ON CONFLICT (monitor_id) DO NOTHING",
        )
        .bind(m)
        .bind(info.get("valid").and_then(Value::as_bool).unwrap_or(false))
        .bind(leaf.get("validTo").and_then(cert_time))
        .bind(first["days_remaining"].as_i64())
        .bind(first["subject"].as_str())
        .bind(first["issuer"].as_str())
        .bind(first["fingerprint256"].as_str())
        .bind(Value::Array(chain))
        .execute(&mut **tx)
        .await?
        .rows_affected();
    }
    c.orphans("monitor_tls_info", lost);
    c.report.add("monitor_tls_info", n);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snake_case_columns() {
        assert_eq!(snake("snmpV3Username"), "snmp_v3_username");
        assert_eq!(
            snake("wsIgnoreSecWebsocketAcceptHeader"),
            "ws_ignore_sec_websocket_accept_header"
        );
        assert_eq!(snake("dns_resolve_type"), "dns_resolve_type");
    }

    #[test]
    fn times() {
        let at = |v: &str| parse_time(&json!(v)).map(|t| t.to_rfc3339());
        assert_eq!(
            at("2026-01-02 03:04:05.678").as_deref(),
            Some("2026-01-02T03:04:05.678+00:00")
        );
        assert_eq!(
            at("2026-01-02T03:04:05Z").as_deref(),
            Some("2026-01-02T03:04:05+00:00")
        );
        assert_eq!(
            cert_time(&json!("Jan  1 00:00:00 2027 GMT")).map(|t| t.to_rfc3339()),
            Some("2027-01-01T00:00:00+00:00".into())
        );
    }

    /// Vector from better-auth 1.7.12 `symmetricEncrypt({ key: "test-auth-secret", data })` run under Node.
    const VECTOR: &str = "6a218473b70f2fc6ea5ae08e30a3c030c107e6e7c4dacccd5ce308041fef06ace1439615af0ed944c31572a676d02e46483ecbe5c1e5c83cc84fa4f635b2595e07edee3df938cb87";

    #[test]
    fn decrypts_better_auth_secrets() {
        let plain = "abcdefghijklmnopqrstuvwxyz012345";
        assert_eq!(
            better_auth_decrypt("test-auth-secret", VECTOR)
                .ok()
                .as_deref(),
            Some(plain)
        );
        assert_eq!(
            better_auth_decrypt("test-auth-secret", &format!("$ba$1${VECTOR}"))
                .ok()
                .as_deref(),
            Some(plain)
        );
        assert!(better_auth_decrypt("other-secret", VECTOR).is_err());
        assert!(better_auth_decrypt("test-auth-secret", "zz").is_err());
    }

    #[test]
    fn base32_rfc4648() {
        assert_eq!(base32(b""), "");
        assert_eq!(base32(b"f"), "MY");
        assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
        assert_eq!(base32(b"Hello!\xde\xad\xbe\xef"), "JBSWY3DPEHPK3PXP");
    }

    #[test]
    fn maintenance_wall_clock_in_its_timezone() {
        let r: Rec = json!({"start_date": "2026-07-01 10:00:00"})
            .as_object()
            .cloned()
            .unwrap_or_default();
        assert_eq!(
            wall_clock(&r, "start_date", "Europe/Berlin").map(|t| t.to_rfc3339()),
            Some("2026-07-01T08:00:00+00:00".into())
        );
    }
}
