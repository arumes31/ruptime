//! Integration tests against real services (ported from upstream test/backend-test/monitors).
//! Ignored by default; start the services and run `cargo test -p ruptime-monitors-svc -- --ignored`:
//! - Postgres: postgres://postgres:ruptime@localhost:55432/agent_monsvc (override with RUPTIME_TEST_PG)
//! - Redis: docker run -d --name ruptime-test-redis -p 56379:6379 redis:7-alpine
//! - MariaDB: docker run -d --name ruptime-test-mysql -p 53306:3306 -e MARIADB_ROOT_PASSWORD=ruptime mariadb:11
//! - Mosquitto (anonymous listener on 1883) published on port 51883
use std::time::Duration;

use ruptime_monitors_svc::{mqtt::Mqtt, mysql::Mysql, postgres::Postgres, redis::Redis};
use ruptime_plugin::ruptime_core::{Monitor, Status};
use ruptime_plugin::{CheckContext, MonitorType};
use serde_json::{Value, json};

fn ctx(kind: &str, config: Value, conditions: Value) -> CheckContext {
    CheckContext {
        monitor: Monitor {
            kind: kind.into(),
            interval: 5,
            hostname: Some("127.0.0.1".into()),
            port: Some(51883),
            config: config.as_object().cloned().unwrap_or_default(),
            conditions,
            ..Default::default()
        },
        http: reqwest::Client::new(),
        proxy: None,
        docker_host: None,
        remote_browser: None,
        children: vec![],
        child_names: vec![],
        children_paused: 0,
        data_dir: String::new(),
        settings: Default::default(),
        state: None,
        last_heartbeat: None,
        now: chrono::Utc::now(),
    }
}

fn pg_url() -> String {
    std::env::var("RUPTIME_TEST_PG")
        .unwrap_or_else(|_| "postgres://postgres:ruptime@localhost:55432/agent_monsvc".into())
}

fn result_condition(op: &str, value: &str) -> Value {
    json!([{"type": "expression", "andOr": "and", "variable": "result", "operator": op, "value": value}])
}

#[tokio::test]
#[ignore = "needs Postgres"]
async fn postgres_up_and_down() {
    let r = Postgres
        .check(&ctx(
            "postgres",
            json!({"databaseConnectionString": pg_url()}),
            json!([]),
        ))
        .await
        .unwrap();
    assert_eq!((r.status, r.msg.as_str()), (Status::Up, ""));
    let bad = json!({"databaseConnectionString": "postgres://postgres:ruptime@127.0.0.1:1/x"});
    assert!(
        Postgres
            .check(&ctx("postgres", bad, json!([])))
            .await
            .is_err()
    );
    let q = json!({"databaseConnectionString": pg_url(), "databaseQuery": "SELECT * FROM no_such_table"});
    assert!(
        Postgres
            .check(&ctx("postgres", q, json!([])))
            .await
            .is_err()
    );
}

#[tokio::test]
#[ignore = "needs MariaDB"]
async fn mysql_rows_and_conditions() {
    // RUPTIME_TEST_MYSQL overrides the address (Windows may reserve port 53306).
    let conn: &'static str = std::env::var("RUPTIME_TEST_MYSQL")
        .unwrap_or_else(|_| "mysql://root@127.0.0.1:53306/test".into())
        .leak();
    let r = Mysql
        .check(&ctx(
            "mysql",
            json!({"databaseConnectionString": conn, "radiusPassword": "ruptime"}),
            json!([]),
        ))
        .await
        .unwrap();
    assert_eq!(r.msg, "Rows: 1");

    let cfg = json!({"databaseConnectionString": conn, "radiusPassword": "ruptime", "databaseQuery": "SELECT 42"});
    let r = Mysql
        .check(&ctx("mysql", cfg.clone(), result_condition("equals", "42")))
        .await
        .unwrap();
    assert_eq!(r.msg, "Query did meet specified conditions");
    assert_eq!(r.vars.get("result"), Some(&json!("42")));

    let multi = json!({"databaseConnectionString": conn, "radiusPassword": "ruptime", "databaseQuery": "SELECT 1, 2"});
    let e = Mysql
        .check(&ctx("mysql", multi, result_condition("equals", "1")))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(
        e,
        "Database connection/query failed: Multiple columns were found, expected only one value"
    );

    // A statement without a result set is not "Rows: 0"; an empty result set is.
    let msg = |query: &'static str| async move {
        let cfg = json!({"databaseConnectionString": conn, "radiusPassword": "ruptime", "databaseQuery": query});
        Mysql
            .check(&ctx("mysql", cfg, json!([])))
            .await
            .map(|r| r.msg)
    };
    assert_eq!(
        msg("DO 1").await.unwrap(),
        "No Error, but the result is not an array. Type: object"
    );
    assert_eq!(
        msg("SET @ruptime_test = 1").await.unwrap(),
        "No Error, but the result is not an array. Type: object"
    );
    assert_eq!(
        msg("SELECT 1 FROM DUAL WHERE 1 = 0").await.unwrap(),
        "Rows: 0"
    );

    let bad = json!({"databaseConnectionString": "mysql://root@127.0.0.1:1/test"});
    let e = Mysql
        .check(&ctx("mysql", bad, json!([])))
        .await
        .unwrap_err()
        .to_string();
    assert!(e.starts_with("Database connection/query failed: "), "{e}");
}

#[tokio::test]
#[ignore = "needs Redis"]
async fn redis_ping() {
    install_crypto_provider();
    let r = Redis
        .check(&ctx(
            "redis",
            json!({"databaseConnectionString": "redis://127.0.0.1:56379"}),
            json!([]),
        ))
        .await
        .unwrap();
    assert_eq!(r.msg, "PONG");
    assert!(
        Redis
            .check(&ctx(
                "redis",
                json!({"databaseConnectionString": "redis://127.0.0.1:1"}),
                json!([])
            ))
            .await
            .is_err()
    );
}

/// Publish a retained message so the monitor receives it right after subscribing.
async fn publish_retained(topic: &str, payload: &str) {
    let opts = rumqttc::MqttOptions::new(
        format!("pub-{}", rand::random::<u32>()),
        rumqttc::Broker::tcp("127.0.0.1", 51883),
    );
    let (client, mut ev) = rumqttc::AsyncClient::builder(opts).build();
    client
        .publish(
            topic,
            payload.as_bytes().to_vec(),
            rumqttc::PublishOptions::at_least_once().retained(),
        )
        .await
        .unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(5), async {
        while let Ok(e) = ev.poll().await {
            if matches!(e, rumqttc::Event::Incoming(rumqttc::Packet::PubAck(_))) {
                break;
            }
        }
    })
    .await;
}

async fn mqtt_check(
    sub: &str,
    publish: &str,
    payload: &str,
    extra: Value,
    conditions: Value,
) -> anyhow::Result<String> {
    let unique = format!("ruptime-{}", rand::random::<u32>());
    publish_retained(&format!("{unique}/{publish}"), payload).await;
    let mut cfg = json!({"mqttTopic": format!("{unique}/{sub}"), "mqttSuccessMessage": "KEYWORD", "jsonPath": "firstProp", "expectedValue": "KEYWORD"});
    if let (Some(c), Some(e)) = (cfg.as_object_mut(), extra.as_object()) {
        c.extend(e.clone());
    }
    let r = Mqtt.check(&ctx("mqtt", cfg, conditions)).await?;
    Ok(r.msg.replace(&format!("{unique}/"), ""))
}

#[tokio::test]
#[ignore = "needs Mosquitto"]
async fn mqtt_keyword_and_wildcards() {
    let none = json!({});
    assert_eq!(
        mqtt_check("test", "test", "-> KEYWORD <-", none.clone(), json!([]))
            .await
            .unwrap(),
        "Topic: test; Message: -> KEYWORD <-"
    );
    assert_eq!(
        mqtt_check("a/#", "a/b/c", "-> KEYWORD <-", none.clone(), json!([]))
            .await
            .unwrap(),
        "Topic: a/b/c; Message: -> KEYWORD <-"
    );
    assert_eq!(
        mqtt_check("a/+/c", "a/b/c", "-> KEYWORD <-", none.clone(), json!([]))
            .await
            .unwrap(),
        "Topic: a/b/c; Message: -> KEYWORD <-"
    );
    let e = mqtt_check("x/y/z", "a/b/c", "message", none.clone(), json!([]))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(e, "Timeout, Message not received");
    let e = mqtt_check(
        "test",
        "test",
        "-> foo <-",
        json!({"mqttCheckType": "keyword"}),
        json!([]),
    )
    .await
    .unwrap_err()
    .to_string();
    assert!(e.starts_with("Message Mismatch - Topic: ruptime-"), "{e}");
}

#[tokio::test]
#[ignore = "needs Mosquitto"]
async fn mqtt_json_query_and_conditions() {
    let jq = json!({"mqttCheckType": "json-query"});
    let ok = mqtt_check(
        "test",
        "test",
        r#"{"firstProp":"KEYWORD"}"#,
        jq.clone(),
        json!([]),
    )
    .await
    .unwrap();
    assert_eq!(ok, "Message received, expected value is found");
    let e = mqtt_check("test", "test", r#"{"firstProp":"other"}"#, jq, json!([]))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(
        e,
        "Message received but value is not equal to expected value, value was: [other]"
    );

    let cond = json!([{"type": "expression", "andOr": "and", "variable": "message", "operator": "contains", "value": "KEYWORD"}]);
    let r = mqtt_check("test", "test", "-> KEYWORD <-", json!({}), cond)
        .await
        .unwrap();
    assert_eq!(r, "Topic: test; Message: -> KEYWORD <-");
}

/// TLS client setup must not panic even though rustls is built with both ring and aws-lc-rs.
#[tokio::test]
async fn tls_paths_error_instead_of_panicking() {
    install_crypto_provider();
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            drop(s);
        }
    });
    let mut c = ctx("mqtt", json!({"mqttTopic": "t"}), json!([]));
    c.monitor.hostname = Some("mqtts://127.0.0.1".into());
    c.monitor.port = Some(i32::from(port));
    c.monitor.interval = 2;
    assert!(Mqtt.check(&c).await.is_err());
    c.monitor.hostname = Some("wss://127.0.0.1".into());
    assert!(Mqtt.check(&c).await.is_err());
    let r = json!({"databaseConnectionString": format!("rediss://127.0.0.1:{port}")});
    assert!(Redis.check(&ctx("redis", r, json!([]))).await.is_err());
    let m = json!({"databaseConnectionString": format!("mongodb://127.0.0.1:{port}/?tls=true&serverSelectionTimeoutMS=1000")});
    assert!(
        ruptime_monitors_svc::mongodb::Mongodb
            .check(&ctx("mongodb", m, json!([])))
            .await
            .is_err()
    );
    let pg = json!({"databaseConnectionString": format!("postgres://u:p@127.0.0.1:{port}/x?sslmode=require")});
    assert!(
        Postgres
            .check(&ctx("postgres", pg, json!([])))
            .await
            .is_err()
    );
}

/// A broker behind a proxy that keeps the WebSocket alive with pings: they are no MQTT data.
#[tokio::test]
async fn mqtt_over_websocket_ignores_pings() {
    use futures::{SinkExt, StreamExt};
    use tokio_tungstenite::tungstenite::{Message, handshake::server};
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = l.local_addr().unwrap().port();
    let broker = tokio::spawn(async move {
        let (s, _) = l.accept().await.unwrap();
        let mqtt = |r: &server::Request, mut res: server::Response| {
            assert_eq!(r.uri().path(), "/mqtt");
            let name = "sec-websocket-protocol";
            res.headers_mut().insert(name, r.headers()[name].clone());
            Ok(res)
        };
        let mut ws = tokio_tungstenite::accept_hdr_async(s, mqtt).await.unwrap();
        let connect = ws.next().await.unwrap().unwrap().into_data();
        // Flags of the CONNECT packet: clean session and a user name, no password.
        assert_eq!(connect[9], 0b1000_0010);
        ws.send(Message::Ping(Default::default())).await.unwrap();
        ws.send(Message::binary(vec![0x20, 2, 0, 0])).await.unwrap();
        let subscribe = loop {
            if let Message::Binary(b) = ws.next().await.unwrap().unwrap() {
                break b;
            }
        };
        ws.send(Message::Ping("alive".into())).await.unwrap();
        ws.send(Message::binary(vec![
            0x90,
            3,
            subscribe[2],
            subscribe[3],
            0,
        ]))
        .await
        .unwrap();
        ws.send(Message::Ping(Default::default())).await.unwrap();
        ws.send(Message::binary(b"\x30\x05\x00\x01tup".to_vec()))
            .await
            .unwrap();
        while ws.next().await.is_some_and(|m| m.is_ok()) {}
    });
    let config = json!({"mqttTopic": "t", "mqttWebsocketPath": "mqtt", "mqttUsername": "token"});
    let mut c = ctx("mqtt", config, json!([]));
    c.monitor.hostname = Some("ws://127.0.0.1".into());
    c.monitor.port = Some(i32::from(port));
    let r = Mqtt.check(&c).await.unwrap();
    assert_eq!(r.msg, "Topic: t; Message: up");
    broker.abort();
}

fn docker_ctx(container: &str) -> CheckContext {
    let mut c = ctx("docker", json!({"docker_container": container}), json!([]));
    c.docker_host = Some(ruptime_plugin::ruptime_core::DockerHost {
        id: 1,
        name: "local".into(),
        docker_type: "socket".into(),
        docker_daemon: if cfg!(windows) {
            "npipe:////./pipe/docker_engine".into()
        } else {
            "/var/run/docker.sock".into()
        },
    });
    c
}

#[tokio::test]
#[ignore = "needs a local Docker daemon and the ruptime-test-redis container"]
async fn docker_socket() {
    let host = docker_ctx("x").docker_host.unwrap();
    let msg = ruptime_monitors_svc::docker::test_host(&host, "")
        .await
        .unwrap();
    assert!(
        msg.starts_with("Connected Successfully. Amount of containers: "),
        "{msg}"
    );
    let r = ruptime_monitors_svc::docker::Docker
        .check(&docker_ctx("ruptime-test-redis"))
        .await
        .unwrap();
    assert_eq!(r.status, Status::Up);
    assert!(
        r.msg
            .starts_with("Container has not reported health and is currently running."),
        "{}",
        r.msg
    );
    let e = ruptime_monitors_svc::docker::Docker
        .check(&docker_ctx("no-such-container-xyz"))
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "Request failed with status code 404");
}

/// docker run -d --privileged --name ruptime-test-dind -p 52376:2376 -e DOCKER_TLS_CERTDIR=/certs docker:dind
/// then copy the client certificate: docker cp ruptime-test-dind:/certs/client <dir>, and run with
/// RUPTIME_TEST_DIND_CERTS=<dir>/client
#[tokio::test]
#[ignore = "needs the ruptime-test-dind container and RUPTIME_TEST_DIND_CERTS"]
async fn docker_tcp_client_certificate() {
    install_crypto_provider();
    let certs = std::path::PathBuf::from(std::env::var("RUPTIME_TEST_DIND_CERTS").unwrap());
    let data = std::env::temp_dir().join(format!("ruptime-docker-tls-{}", std::process::id()));
    let host = ruptime_plugin::ruptime_core::DockerHost {
        id: 1,
        name: "dind".into(),
        docker_type: "tcp".into(),
        docker_daemon: "https://localhost:52376".into(),
    };
    let test = || ruptime_monitors_svc::docker::test_host(&host, data.to_str().unwrap());
    // No certificate directory: the daemon's private CA is not trusted and no client certificate is sent.
    assert!(test().await.is_err());
    let dir = data.join("docker-tls").join("localhost");
    std::fs::create_dir_all(&dir).unwrap();
    for f in ["ca.pem", "cert.pem", "key.pem"] {
        std::fs::copy(certs.join(f), dir.join(f)).unwrap();
    }
    assert_eq!(
        test().await.unwrap(),
        "Connected Successfully, but there are no containers?"
    );
    // The check uses the same client; "ignore TLS" plays no part.
    let mut c = docker_ctx("nope");
    c.docker_host = Some(host.clone());
    c.data_dir = data.to_string_lossy().into_owned();
    let e = ruptime_monitors_svc::docker::Docker
        .check(&c)
        .await
        .unwrap_err();
    assert_eq!(e.to_string(), "Request failed with status code 404");
    let _ = std::fs::remove_dir_all(&data);
}

fn sftp_ctx(extra: Value) -> CheckContext {
    let mut cfg = json!({"sshUsername": "foo", "sshPassword": "pass"});
    if let (Some(c), Some(e)) = (cfg.as_object_mut(), extra.as_object()) {
        c.extend(e.clone());
    }
    let mut c = ctx("sftp", cfg, json!([]));
    c.monitor.port = Some(52222);
    c.monitor.timeout = 10.0;
    c
}

#[tokio::test]
#[ignore = "needs docker run -d --name ruptime-test-sftp -p 52222:22 atmoz/sftp foo:pass:::upload"]
async fn sftp_password_and_paths() {
    use ruptime_monitors_svc::sftp::Sftp;
    let r = Sftp.check(&sftp_ctx(json!({}))).await.unwrap();
    assert_eq!(r.msg, "SFTP connection successful");
    assert!(r.ping.is_some());
    assert!(
        Sftp.check(&sftp_ctx(json!({"sftpPath": "/upload"})))
            .await
            .is_ok()
    );
    let e = Sftp
        .check(&sftp_ctx(json!({"sftpPath": "/nope"})))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(e, "Path \"/nope\" does not exist on the SFTP server");
    let e = Sftp
        .check(&sftp_ctx(json!({"sshPassword": "wrong"})))
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(e, "All configured authentication methods failed");
}

/// rustls is built with both ring (via sqlx) and aws-lc-rs; the server installs aws-lc-rs at startup, tests do it here.
fn install_crypto_provider() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}
