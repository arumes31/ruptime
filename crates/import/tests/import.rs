//! Imports a SQLite fixture built from upstream's real schema (tests/fixtures/upstream_schema.sql, dumped from a
//! database created by upstream 7ad2b5b) into a fresh Postgres database. Needs the test Postgres
//! (env TEST_DATABASE_URL, default the ruptime-pg container on port 55432, database agent_import).
use serde_json::{Value, json};
use sqlx::sqlite::SqliteConnectOptions;
use sqlx::{Connection, PgPool, Row};

const SCHEMA: &str = include_str!("fixtures/upstream_schema.sql");
const ROWS: &str = include_str!("fixtures/upstream_rows.sql");
const PNG: &[u8] = b"\x89PNG\r\n\x1a\nlogo";

/// id, username, active, timezone, twofa_enabled, twofa_secret
type UserRow = (i64, String, bool, Option<String>, bool, Option<String>);

async fn fresh_pg() -> PgPool {
    let url = std::env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:ruptime@localhost:55432/agent_import".into());
    let pool = PgPool::connect(&url).await.expect("test postgres");
    sqlx::raw_sql("DROP SCHEMA public CASCADE; CREATE SCHEMA public;")
        .execute(&pool)
        .await
        .expect("reset schema");
    sqlx::migrate!("../../migrations")
        .run(&pool)
        .await
        .expect("migrate");
    pool
}

/// Fixture heartbeats are relative to "now" in the SQL, so the 24 h window is exercised.
async fn sqlite_fixture(dir: &std::path::Path) -> String {
    std::fs::create_dir_all(dir.join("upload")).expect("dir");
    std::fs::write(dir.join("upload").join("logo1.png"), PNG).expect("logo");
    // Upstream's data/db-config.json: the importer reads authSecret from it.
    std::fs::write(
        dir.join("db-config.json"),
        r#"{"type":"sqlite","authSecret":"test-auth-secret"}"#,
    )
    .expect("db-config");
    let path = dir.join("kuma.db");
    let _ = std::fs::remove_file(&path);
    let mut conn = sqlx::SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await
    .expect("sqlite");
    sqlx::raw_sql(SCHEMA)
        .execute(&mut conn)
        .await
        .expect("schema");
    sqlx::raw_sql(ROWS).execute(&mut conn).await.expect("rows");
    conn.close().await.expect("close");
    path.to_string_lossy().into_owned()
}

async fn scalar<T>(pool: &PgPool, sql: &'static str) -> T
where
    T: Send + Unpin + for<'r> sqlx::Decode<'r, sqlx::Postgres> + sqlx::Type<sqlx::Postgres>,
{
    sqlx::query_scalar(sql).fetch_one(pool).await.expect(sql)
}

#[tokio::test]
async fn imports_sqlite_database() {
    let pool = fresh_pg().await;
    let dir = std::env::temp_dir().join(format!("ruptime-import-{}", std::process::id()));
    let src = sqlite_fixture(&dir).await;

    let report = ruptime_import::import_upstream(&pool, &src, &Default::default())
        .await
        .expect("import");
    let text = report.to_string();
    println!("{text}");
    for (table, n) in [
        ("monitors", 5),
        ("notifications", 1),
        ("monitor_notifications", 1),
        ("tags", 1),
        ("monitor_tags", 1),
        ("proxies", 1),
        ("docker_hosts", 1),
        ("remote_browsers", 1),
        ("status_pages", 1),
        ("status_page_domains", 1),
        ("status_page_groups", 1),
        ("status_page_group_monitors", 1),
        ("incidents", 1),
        ("maintenance", 2),
        ("monitor_maintenance", 1),
        ("maintenance_status_pages", 1),
        ("heartbeats", 3),
        ("stat_minutely", 1),
        ("stat_hourly", 1),
        ("stat_daily", 1),
        ("monitor_tls_info", 1),
        ("users", 5),
        ("api_keys", 3),
    ] {
        assert_eq!(report.counts.get(table), Some(&n), "{table}\n{text}");
    }
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("2 upstream API key(s) not imported")),
        "{text}"
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("`nopass` has no password")),
        "{text}"
    );
    // upstream 1.x SHA-1 hashes are verified by ruptime-auth (and upgraded on login), so no warning
    assert!(!text.contains("must be reset"), "{text}");
    assert!(!text.contains("2FA disabled"), "{text}");
    assert!(report.warnings.iter().any(|w| w.contains("disableAuth")));
    assert!(report.warnings.iter().any(|w| w.contains("monitor_tag")));

    // Accounts: better-auth wins over the legacy row with the same username; hashes verify with ruptime-auth.
    let users: Vec<UserRow> = sqlx::query_as(
        "SELECT id, username, active, timezone, twofa_enabled, twofa_secret FROM users ORDER BY id",
    )
    .fetch_all(&pool)
    .await
    .expect("users");
    let abc = "MFRGGZDFMZTWQ2LKNNWG23TPOBYXE43UOV3HO6DZPIYDCMRTGQ2Q"; // base32("abc..z012345")
    assert_eq!(
        users,
        vec![
            (
                1,
                "admin".into(),
                true,
                Some("Europe/Berlin".into()),
                true,
                Some(abc.into())
            ),
            (
                2,
                "old".into(),
                true,
                None,
                true,
                Some("JBSWY3DPEHPK3PXP".into())
            ),
            // Merged without a better-auth password or 2FA: legacy hash and 2FA kept.
            (
                4,
                "merged".into(),
                true,
                None,
                true,
                Some("JBSWY3DPEHPK3PXP".into())
            ),
            (5, "sha".into(), true, None, false, None),
            (6, "ops".into(), false, None, false, None),
        ]
    );
    // These accounts have 2FA (verify_password refuses them), so check the stored hashes directly.
    assert!(
        ruptime_auth::password_matches(&pool, 1, "better-pass")
            .await
            .expect("verify")
    );
    assert!(
        !ruptime_auth::password_matches(&pool, 1, "legacy-pass")
            .await
            .expect("verify")
    );
    assert!(
        ruptime_auth::password_matches(&pool, 2, "legacy-pass")
            .await
            .expect("verify")
    );
    assert!(
        ruptime_auth::password_matches(&pool, 4, "legacy-pass")
            .await
            .expect("verify")
    );
    // uk10 belongs to an account that was not imported: it must not work for anyone.
    assert_eq!(
        ruptime_auth::verify_api_key(&pool, "uk10_key-secret").await,
        None
    );
    assert_eq!(
        ruptime_auth::verify_api_key(&pool, "uk7_key-secret").await,
        Some(1)
    );
    assert_eq!(
        ruptime_auth::verify_api_key(&pool, "uk8_key-secret").await,
        Some(1)
    );
    assert_eq!(ruptime_auth::verify_api_key(&pool, "uk8_wrong").await, None);
    assert_eq!(
        ruptime_auth::verify_api_key(&pool, "kuma_test_api_key").await,
        Some(1)
    );
    assert_eq!(
        ruptime_auth::verify_api_key(&pool, "kuma_wrong_key").await,
        None
    );
    let (id, hash, expires): (i64, String, Option<chrono::DateTime<chrono::Utc>>) =
        sqlx::query_as("SELECT id, key_hash, expires FROM api_keys WHERE name = 'ba-key'")
            .fetch_one(&pool)
            .await
            .expect("ba key");
    assert_eq!(id, 9, "after the legacy ids 7 and 8");
    assert_eq!(
        hash,
        ruptime_auth::better_auth_key_hash("kuma_test_api_key")
    );
    assert_eq!(
        expires.map(|t| t.to_rfc3339()).as_deref(),
        Some("2100-01-01T00:00:00+00:00")
    );

    // HTTP monitor: columns + type-specific config.
    let row = sqlx::query("SELECT name, type, interval, max_retries, timeout, url, proxy_id, accepted_statuscodes, ignore_tls, config, parent_id FROM monitors WHERE id = 1")
        .fetch_one(&pool)
        .await
        .expect("monitor 1");
    assert_eq!(row.get::<String, _>("name"), "Web");
    assert_eq!(row.get::<String, _>("type"), "http");
    assert_eq!(row.get::<i32, _>("interval"), 30);
    assert_eq!(row.get::<i32, _>("max_retries"), 2);
    assert_eq!(row.get::<f64, _>("timeout"), 24.0);
    assert_eq!(
        row.get::<Option<String>, _>("url").as_deref(),
        Some("https://example.com")
    );
    assert_eq!(row.get::<Option<i64>, _>("proxy_id"), Some(1));
    assert_eq!(
        row.get::<Value, _>("accepted_statuscodes"),
        json!(["200-299", "301"])
    );
    assert!(row.get::<bool, _>("ignore_tls"));
    assert_eq!(row.get::<Option<i64>, _>("parent_id"), Some(4));
    let config: Value = row.get("config");
    assert_eq!(config["method"], "POST");
    assert_eq!(config["body"], "{\"a\":1}");
    assert_eq!(config["invertKeyword"], json!(false));
    assert_eq!(config["keyword"], "ok");
    assert_eq!(config["basic_auth_user"], "u");
    assert_eq!(config["cacheBust"], json!(true));
    assert_eq!(config["maxredirects"], json!(5));

    // Kafka: JSON text columns become JSON; system service name sits in upstream's config column.
    let config: Value = scalar(&pool, "SELECT config FROM monitors WHERE id = 2").await;
    assert_eq!(
        config["kafkaProducerBrokers"],
        json!(["k1:9092", "k2:9092"])
    );
    assert_eq!(
        config["kafkaProducerSaslOptions"],
        json!({"mechanism": "plain", "username": "ku", "password": "kp"})
    );
    assert_eq!(config["kafkaProducerSsl"], json!(true));
    let config: Value = scalar(&pool, "SELECT config FROM monitors WHERE id = 3").await;
    assert_eq!(config["systemServiceName"], "nginx");
    let push: Option<String> = scalar(&pool, "SELECT push_token FROM monitors WHERE id = 5").await;
    assert_eq!(push.as_deref(), Some("pushtoken123"));

    let n: Value = scalar(&pool, "SELECT config FROM notifications WHERE id = 1").await;
    assert_eq!(n["discordWebhookUrl"], "https://discord.example/hook");
    assert!(n.get("type").is_none() && n.get("name").is_none());
    let provider: String = scalar(&pool, "SELECT provider FROM notifications WHERE id = 1").await;
    assert_eq!(provider, "discord");

    let entry: Value = scalar(&pool, "SELECT value FROM settings WHERE key = 'entryPage'").await;
    assert_eq!(entry, json!("statusPage-main"));
    let days: Value = scalar(
        &pool,
        "SELECT value FROM settings WHERE key = 'tlsExpiryNotifyDays'",
    )
    .await;
    assert_eq!(days, json!([7, 14]));
    let unknown: bool = scalar(
        &pool,
        "SELECT EXISTS(SELECT 1 FROM settings WHERE key IN ('jwtSecret', 'disableAuth'))",
    )
    .await;
    assert!(!unknown);

    // Status page: uploaded logo inlined, analytics, domain, group.
    let icon: Option<String> = scalar(&pool, "SELECT icon FROM status_pages WHERE id = 1").await;
    assert!(
        icon.unwrap_or_default()
            .starts_with("data:image/png;base64,")
    );
    let resolved: bool = scalar(&pool, "SELECT resolved FROM incidents WHERE id = 1").await;
    assert!(resolved);

    // Maintenance: wall clock in Europe/Berlin -> UTC; weekdays Sunday 0 -> 7; cron duration seconds -> minutes.
    let start: chrono::DateTime<chrono::Utc> =
        scalar(&pool, "SELECT start_date FROM maintenance WHERE id = 1").await;
    assert_eq!(start.to_rfc3339(), "2026-07-01T08:00:00+00:00");
    let weekdays: Value = scalar(&pool, "SELECT weekdays FROM maintenance WHERE id = 1").await;
    assert_eq!(weekdays, json!([1, 7]));
    let start_time: Option<String> =
        scalar(&pool, "SELECT start_time FROM maintenance WHERE id = 1").await;
    assert_eq!(start_time.as_deref(), Some("10:00"));
    let duration: Option<i32> =
        scalar(&pool, "SELECT duration FROM maintenance WHERE id = 2").await;
    assert_eq!(duration, Some(90));

    let important: i64 = scalar(&pool, "SELECT COUNT(*) FROM heartbeats WHERE important").await;
    assert_eq!(important, 2);
    let tls = sqlx::query(
        "SELECT valid, subject, days_remaining, chain FROM monitor_tls_info WHERE monitor_id = 1",
    )
    .fetch_one(&pool)
    .await
    .expect("tls");
    assert!(tls.get::<bool, _>("valid"));
    assert_eq!(
        tls.get::<Option<String>, _>("subject").as_deref(),
        Some("CN=example.com")
    );
    assert_eq!(tls.get::<Option<i64>, _>("days_remaining"), Some(30));
    assert_eq!(
        tls.get::<Value, _>("chain").as_array().map(Vec::len),
        Some(2)
    );

    // Sequences continue after the imported ids.
    let next: i64 = scalar(
        &pool,
        "INSERT INTO monitors (name, type) VALUES ('new', 'http') RETURNING id",
    )
    .await;
    assert_eq!(next, 6);

    // A second import is refused, nothing changes.
    let err = ruptime_import::import_upstream(&pool, &src, &Default::default())
        .await
        .expect_err("second import");
    assert!(err.to_string().contains("already has monitors"), "{err}");

    // Without the auth secret, the better-auth account comes over with 2FA off (legacy 2FA is plain).
    std::fs::remove_file(dir.join("db-config.json")).expect("rm db-config");
    let pool = fresh_pg().await;
    let report = ruptime_import::import_upstream(&pool, &src, &Default::default())
        .await
        .expect("import without secret");
    assert!(
        report
            .to_string()
            .contains("1 user(s) imported with 2FA disabled"),
        "{report}"
    );
    let twofa: Vec<bool> = sqlx::query_scalar("SELECT twofa_enabled FROM users ORDER BY id")
        .fetch_all(&pool)
        .await
        .expect("2fa");
    assert_eq!(twofa, vec![false, true, true, false, false]);
    // The secret can also be passed explicitly.
    let pool = fresh_pg().await;
    let opts = ruptime_import::ImportOptions {
        auth_secret: Some("test-auth-secret".into()),
    };
    ruptime_import::import_upstream(&pool, &src, &opts)
        .await
        .expect("import with secret");
    let on: bool = scalar(&pool, "SELECT twofa_enabled FROM users WHERE id = 1").await;
    assert!(on);

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn rejects_missing_file_and_foreign_database() {
    let pool = fresh_pg_isolated().await;
    let err = ruptime_import::import_upstream(&pool, "does/not/exist.db", &Default::default())
        .await
        .expect_err("missing");
    assert!(err.to_string().contains("not found"), "{err}");

    let dir = std::env::temp_dir().join(format!("ruptime-import-foreign-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("dir");
    let path = dir.join("other.db");
    let _ = std::fs::remove_file(&path);
    let mut conn = sqlx::SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true),
    )
    .await
    .expect("sqlite");
    sqlx::raw_sql("CREATE TABLE something (id INTEGER)")
        .execute(&mut conn)
        .await
        .expect("ddl");
    conn.close().await.expect("close");
    let err = ruptime_import::import_upstream(&pool, &path.to_string_lossy(), &Default::default())
        .await
        .expect_err("foreign");
    assert!(
        err.to_string().contains("not an upstream database"),
        "{err}"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// Opening the source fails before Postgres is touched, so this test does not reset the shared database
/// (tests in one binary run in parallel).
async fn fresh_pg_isolated() -> PgPool {
    let url = std::env::var("TEST_DATABASE_URL")
        .unwrap_or_else(|_| "postgres://postgres:ruptime@localhost:55432/agent_import".into());
    PgPool::connect_lazy(&url).expect("pool")
}

/// MariaDB path: run with `cargo test -p ruptime-import -- --ignored` against the ruptime-test-mysql
/// container (env TEST_MYSQL_URL, default root:ruptime@localhost:43306). Uses a trimmed upstream schema.
#[tokio::test]
#[ignore = "needs the MariaDB test container"]
async fn imports_mariadb_database() {
    let base = std::env::var("TEST_MYSQL_URL")
        .unwrap_or_else(|_| "mysql://root:ruptime@localhost:43306".into());
    let mut admin = sqlx::MySqlConnection::connect(&base)
        .await
        .expect("mariadb");
    sqlx::raw_sql(
        "DROP DATABASE IF EXISTS ruptime_import_test; CREATE DATABASE ruptime_import_test; USE ruptime_import_test;
         CREATE TABLE monitor (id INT UNSIGNED PRIMARY KEY, name VARCHAR(150), type VARCHAR(20), active TINYINT(1),
           `interval` INT, url TEXT, parent INT UNSIGNED NULL, invert_keyword TINYINT(1), method VARCHAR(10),
           accepted_statuscodes_json TEXT, kafka_producer_brokers TEXT, created_date DATETIME, timeout DOUBLE,
           config LONGTEXT);
         CREATE TABLE `group` (id INT UNSIGNED NULL, name VARCHAR(255), status_page_id INT UNSIGNED,
           public TINYINT(1), weight INT);
         CREATE TABLE status_page (id INT UNSIGNED PRIMARY KEY, slug VARCHAR(255), title VARCHAR(255));
         CREATE TABLE heartbeat (id INT UNSIGNED PRIMARY KEY, monitor_id INT UNSIGNED, status SMALLINT,
           msg TEXT, time DATETIME(3), ping DOUBLE, duration INT, important TINYINT(1));
         INSERT INTO monitor VALUES (1, 'Maria', 'http', 1, 45, 'https://m.example', NULL, 1, 'GET',
           '[\"200-299\"]', '[]', '2025-01-01 00:00:00', 30.5, '{}');
         INSERT INTO status_page VALUES (1, 'sp', 'SP');
         INSERT INTO `group` VALUES (1, 'G', 1, 1, 1), (NULL, 'no id', 1, 1, 2);
         INSERT INTO heartbeat VALUES (1, 1, 1, 'ok', UTC_TIMESTAMP(3), 12.5, 45, 1);",
    )
    .execute(&mut admin)
    .await
    .expect("mariadb fixture");
    admin.close().await.expect("close");

    let pool = fresh_pg().await;
    let report = ruptime_import::import_upstream(
        &pool,
        &format!(
            "{}/ruptime_import_test",
            base.replace("mysql://", "mariadb://")
        ),
        &Default::default(),
    )
    .await
    .expect("import");
    assert_eq!(report.counts.get("monitors"), Some(&1), "{report}");
    assert_eq!(
        report.counts.get("status_page_groups"),
        Some(&1),
        "{report}"
    );
    assert_eq!(report.counts.get("heartbeats"), Some(&1), "{report}");
    assert!(
        report
            .warnings
            .iter()
            .any(|w| w.contains("A row of upstream `group` has no id, skipped")),
        "{report}"
    );
    let config: Value = scalar(&pool, "SELECT config FROM monitors WHERE id = 1").await;
    assert_eq!(config["invertKeyword"], json!(true));
    assert_eq!(config["kafkaProducerBrokers"], json!([]));
    let timeout: f64 = scalar(&pool, "SELECT timeout FROM monitors WHERE id = 1").await;
    assert_eq!(timeout, 30.5);
}
