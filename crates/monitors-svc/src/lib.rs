//! Monitor types. OWNER: monitors-svc agent. Add a module per type; keep `all()` listing every type.
use std::sync::Arc;

use ruptime_plugin::MonitorType;
use ruptime_plugin::ruptime_core::Monitor;

mod util;

#[cfg(target_os = "linux")]
pub mod confine;
pub mod docker;
pub mod gamedig;
pub mod kafka_producer;
pub mod mongodb;
pub mod mqtt;
pub mod mysql;
pub mod oracledb;
pub mod pm2;
pub mod postgres;
pub mod rabbitmq;
pub mod radius;
pub mod real_browser;
pub mod redis;
pub mod sftp;
pub mod sqlserver;
pub mod steam;
pub mod system_service;

pub fn all() -> Vec<Arc<dyn MonitorType>> {
    vec![
        Arc::new(postgres::Postgres),
        Arc::new(mysql::Mysql),
        Arc::new(sqlserver::Sqlserver),
        Arc::new(mongodb::Mongodb),
        Arc::new(redis::Redis),
        Arc::new(mqtt::Mqtt),
        Arc::new(rabbitmq::Rabbitmq),
        Arc::new(kafka_producer::KafkaProducer),
        Arc::new(sftp::Sftp),
        Arc::new(docker::Docker),
        Arc::new(pm2::Pm2),
        Arc::new(system_service::SystemService),
        Arc::new(steam::Steam),
        Arc::new(gamedig::Gamedig),
        Arc::new(real_browser::RealBrowser),
        Arc::new(oracledb::Oracledb),
        Arc::new(radius::Radius),
    ]
}

/// Upstream `Monitor.validate()` (server/model/monitor.js) for the types of this crate: the checks
/// made when a monitor is saved. The error text is shown to the user.
pub fn validate(monitor: &Monitor) -> anyhow::Result<()> {
    let m = monitor;
    for (key, label) in [
        ("kafkaProducerBrokers", "Kafka Producer Brokers"),
        ("kafkaProducerSaslOptions", "Kafka Producer SASL Options"),
        ("rabbitmqNodes", "RabbitMQ Nodes"),
    ] {
        // upstream skips empty values
        if m.config.get(key).and_then(|v| v.as_str()) == Some("") {
            continue;
        }
        util::cfg_json(m, key).map_err(|e| anyhow::anyhow!("{label} must be valid JSON: {e}"))?;
    }
    match m.kind.as_str() {
        "system-service" | "pm2" => {
            let name = util::cfg_str(m, "systemServiceName");
            let name = name.trim();
            let pm2 = m.kind == "pm2";
            if name.is_empty() {
                anyhow::bail!(if pm2 {
                    "PM2 process name is required."
                } else {
                    "Service Name is required."
                });
            }
            if pm2 && name.chars().any(|c| c < ' ' || c == '\u{7f}') {
                anyhow::bail!("Invalid PM2 process name.");
            }
            if !pm2
                && !name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || "._-@".contains(c))
            {
                anyhow::bail!(
                    "Invalid service name. Please use the internal Service Name (no spaces)."
                );
            }
        }
        "real-browser" => {
            real_browser::screenshot_delay(m)?;
        }
        "mongodb" => {
            let query = util::cfg_str(m, "databaseQuery");
            if !query.is_empty() {
                serde_json::from_str::<serde_json::Value>(&query)
                    .map_err(|e| anyhow::anyhow!("Invalid JSON in database query: {e}"))?;
            }
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn err(kind: &str, interval: i32, config: serde_json::Value) -> String {
        validate(&Monitor {
            kind: kind.into(),
            interval,
            config: config.as_object().cloned().unwrap_or_default(),
            ..Default::default()
        })
        .map_or_else(|e| e.to_string(), |()| String::new())
    }

    #[test]
    fn save_time_validation() {
        assert_eq!(
            err("system-service", 60, json!({"systemServiceName": "  "})),
            "Service Name is required."
        );
        assert_eq!(err("pm2", 60, json!({})), "PM2 process name is required.");
        assert_eq!(
            err("system-service", 60, json!({"systemServiceName": "my svc"})),
            "Invalid service name. Please use the internal Service Name (no spaces)."
        );
        assert_eq!(
            err(
                "system-service",
                60,
                json!({"systemServiceName": " nginx@1.service "})
            ),
            ""
        );
        assert_eq!(
            err("pm2", 60, json!({"systemServiceName": "a\u{7}b"})),
            "Invalid PM2 process name."
        );
        assert_eq!(err("pm2", 60, json!({"systemServiceName": "my api"})), "");
        // upstream only rejects C0 controls and DEL
        assert_eq!(
            err("pm2", 60, json!({"systemServiceName": "a\u{7f}"})),
            "Invalid PM2 process name."
        );
        assert_eq!(err("pm2", 60, json!({"systemServiceName": "a\u{85}"})), "");
        assert!(
            err("mongodb", 60, json!({"databaseQuery": "{ping: 1"}))
                .starts_with("Invalid JSON in database query: ")
        );
        assert_eq!(
            err("mongodb", 60, json!({"databaseQuery": "{\"ping\": 1}"})),
            ""
        );
        assert_eq!(err("mongodb", 60, json!({"databaseQuery": ""})), "");
        assert!(
            err(
                "kafka-producer",
                60,
                json!({"kafkaProducerBrokers": "[oops"})
            )
            .starts_with("Kafka Producer Brokers must be valid JSON: ")
        );
        assert!(
            err("rabbitmq", 60, json!({"rabbitmqNodes": "nope"}))
                .starts_with("RabbitMQ Nodes must be valid JSON: ")
        );
        assert_eq!(
            err("rabbitmq", 60, json!({"rabbitmqNodes": ["http://a:15672"]})),
            ""
        );
    }

    #[test]
    fn screenshot_delay_bounds() {
        let e =
            |delay: serde_json::Value| err("real-browser", 60, json!({"screenshot_delay": delay}));
        assert_eq!(e(json!(0)), "");
        assert_eq!(e(json!(29999)), "");
        assert_eq!(e(json!("1500")), "");
        assert_eq!(e(json!(null)), "");
        assert_eq!(
            e(json!(-1)),
            "Screenshot delay must be a non-negative number"
        );
        assert_eq!(
            e(json!("abc")),
            "Screenshot delay must be a non-negative number"
        );
        assert_eq!(
            e(json!(30000)),
            "Screenshot delay must be less than 30000ms (0.5 \u{d7} interval)"
        );
        assert_eq!(
            e(json!(48000)),
            "Screenshot delay must be less than 48000ms (0.8 \u{d7} interval)"
        );
    }
}
