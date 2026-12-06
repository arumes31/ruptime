//! Monitor type `kafka-producer`. Upstream: server/model/monitor.js (kafka-producer branch),
//! server/util.ts `kafkaProducerAsync`.
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rskafka::client::error::ProtocolError;
use rskafka::client::partition::{Compression, UnknownTopicHandling};
use rskafka::client::{ClientBuilder, Credentials, SaslConfig};
use rskafka::record::Record;
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{Field, Monitor};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use serde_json::Value;

use crate::util::{cfg_bool, cfg_json, cfg_str, elapsed_ms, interval_deadline};

pub struct KafkaProducer;

fn brokers(m: &Monitor) -> anyhow::Result<Vec<String>> {
    match cfg_json(m, "kafkaProducerBrokers")? {
        Value::Array(a) => Ok(a
            .iter()
            .filter_map(Value::as_str)
            .map(String::from)
            .collect()),
        _ => anyhow::bail!("Invalid Kafka brokers"),
    }
}

/// Form keys of the SASL settings -> key inside upstream's `kafkaProducerSaslOptions` object.
const SASL_KEYS: [(&str, &str); 7] = [
    ("kafkaProducerSaslMechanism", "mechanism"),
    ("kafkaProducerSaslUsername", "username"),
    ("kafkaProducerSaslPassword", "password"),
    (
        "kafkaProducerSaslAuthorizationIdentity",
        "authorizationIdentity",
    ),
    ("kafkaProducerSaslAccessKeyId", "accessKeyId"),
    ("kafkaProducerSaslSecretAccessKey", "secretAccessKey"),
    ("kafkaProducerSaslSessionToken", "sessionToken"),
];

/// The SASL options in upstream's shape: the `kafkaProducerSaslOptions` object (imported and older
/// monitors), overridden by the flat form keys of [`SASL_KEYS`] when those are present.
fn sasl_options(m: &Monitor) -> Value {
    let mut opts = match cfg_json(m, "kafkaProducerSaslOptions") {
        Ok(Value::Object(o)) => o,
        _ => serde_json::Map::new(),
    };
    for (flat, key) in SASL_KEYS {
        if let Some(v) = m.config.get(flat).filter(|v| !v.is_null()) {
            opts.insert(key.into(), v.clone());
        }
    }
    Value::Object(opts)
}

/// kafkajs SASL options -> rskafka; `None` mechanism means no SASL.
fn sasl(opts: &Value) -> anyhow::Result<Option<SaslConfig>> {
    let s = |k: &str| {
        opts.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let creds = || Credentials::new(s("username"), s("password"));
    Ok(match s("mechanism").as_str() {
        "" | "None" => None,
        "plain" => Some(SaslConfig::Plain(creds())),
        "scram-sha-256" => Some(SaslConfig::ScramSha256(creds())),
        "scram-sha-512" => Some(SaslConfig::ScramSha512(creds())),
        // kafkajs' `aws` is the SASL mechanism named "AWS" (authorizationIdentity, accessKeyId,
        // secretAccessKey and sessionToken joined by NUL). rskafka only speaks PLAIN, SCRAM and
        // OAUTHBEARER and offers no hook for another mechanism.
        "aws" => anyhow::bail!(
            "Error in producer connection: SASL mechanism 'aws' is not supported by ruptime's Kafka client (available: plain, scram-sha-256, scram-sha-512)"
        ),
        other => {
            anyhow::bail!("Error in producer connection: SASL mechanism '{other}' is not supported")
        }
    })
}

fn tls_config() -> anyhow::Result<Arc<rustls::ClientConfig>> {
    let roots = rustls::RootCertStore {
        roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
    };
    let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
    Ok(Arc::new(
        rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()?
            .with_root_certificates(roots)
            .with_no_client_auth(),
    ))
}

async fn produce(m: &Monitor) -> anyhow::Result<String> {
    let topic = cfg_str(m, "kafkaProducerTopic");
    let sasl_opts = sasl_options(m);
    let connect_timeout = Duration::from_secs_f64(m.timeout.max(1.0));
    let mut builder = ClientBuilder::new(brokers(m)?)
        .client_id(format!("ruptime/{}", env!("CARGO_PKG_VERSION")))
        // kafkajs `retry: { retries: 0 }`: give up quickly instead of retrying forever.
        .backoff_config(rskafka::BackoffConfig {
            deadline: Some(connect_timeout),
            ..Default::default()
        });
    if let Some(s) = sasl(&sasl_opts)? {
        builder = builder.sasl_config(s);
    }
    if cfg_bool(m, "kafkaProducerSsl") {
        builder = builder.tls_config(tls_config()?);
    }
    let client = builder
        .build()
        .await
        .map_err(|e| anyhow::anyhow!("Error in producer connection: {e}"))?;
    // rskafka's per-topic metadata requests always allow broker-side auto-creation, so check existence with
    // an all-topics listing (which never creates) before asking for the partition.
    let exists = client
        .list_topics()
        .await
        .map_err(|e| anyhow::anyhow!("Error in producer connection: {e}"))?
        .iter()
        .any(|t| t.name == topic);
    if !exists {
        if !cfg_bool(m, "kafkaProducerAllowAutoTopicCreation") {
            anyhow::bail!("Error sending message: This server does not host this topic-partition");
        }
        // shortcut: creates 1 partition with the broker's default replication factor (-1),
        // where kafkajs relies on the broker's auto.create.topics.enable.
        let controller = client
            .controller_client()
            .map_err(|e| anyhow::anyhow!("Error in producer connection: {e}"))?;
        match controller.create_topic(topic.as_str(), 1, -1, 5_000).await {
            // Another check may have created it in the meantime.
            Ok(())
            | Err(rskafka::client::error::Error::ServerError {
                protocol_error: ProtocolError::TopicAlreadyExists,
                ..
            }) => {}
            Err(e) => anyhow::bail!("Error sending message: {e}"),
        }
    }
    let partition = client
        .partition_client(topic.as_str(), 0, UnknownTopicHandling::Error)
        .await
        .map_err(|e| anyhow::anyhow!("Error sending message: {e}"))?;
    let record = Record {
        key: None,
        value: Some(cfg_str(m, "kafkaProducerMessage").into_bytes()),
        headers: BTreeMap::new(),
        timestamp: chrono::Utc::now(),
    };
    partition
        .produce(vec![record], Compression::NoCompression)
        .await
        .map_err(|e| anyhow::anyhow!("Error sending message: {e}"))?;
    Ok("Message sent successfully".into())
}

#[async_trait]
impl MonitorType for KafkaProducer {
    fn id(&self) -> &'static str {
        "kafka-producer"
    }
    fn name(&self) -> &'static str {
        "Kafka Producer"
    }
    fn fields(&self) -> Vec<Field> {
        const MECHANISM: &str = "kafkaProducerSaslMechanism";
        const USER_PASS: &[&str] = &["plain", "scram-sha-256", "scram-sha-512"];
        vec![
            Field::json("kafkaProducerBrokers", "Kafka Brokers")
                .required()
                .default_value(Value::Array(vec![]))
                .placeholder("[\"kafka1:9092\", \"kafka2:9092\"]"),
            Field::text("kafkaProducerTopic", "Kafka Topic Name").required(),
            Field::text("kafkaProducerMessage", "Kafka Producer Message").required(),
            Field::bool("kafkaProducerSsl", "Enable Kafka SSL").default_value(false),
            Field::bool("kafkaProducerAllowAutoTopicCreation", "Enable Kafka Producer Auto Topic Creation").default_value(false),
            Field::select(
                "kafkaProducerSaslMechanism",
                "Kafka SASL Mechanism",
                &[
                    ("None", "None"),
                    ("plain", "plain"),
                    ("scram-sha-256", "scram-sha-256"),
                    ("scram-sha-512", "scram-sha-512"),
                    ("aws", "aws"),
                ],
            )
            // No default: an unset key keeps reading `kafkaProducerSaslOptions` of imported monitors.
            .help("Not set means None, or what an imported monitor's SASL options say."),
            Field::text("kafkaProducerSaslUsername", "Username").show_when(MECHANISM, USER_PASS),
            Field::password("kafkaProducerSaslPassword", "Password").show_when(MECHANISM, USER_PASS),
            Field::text("kafkaProducerSaslAuthorizationIdentity", "Authorization Identity")
                .show_when(MECHANISM, &["aws"])
                .help("The AWS mechanism is not supported by ruptime's Kafka client; the check fails with a clear message."),
            Field::text("kafkaProducerSaslAccessKeyId", "AccessKey Id").show_when(MECHANISM, &["aws"]),
            Field::password("kafkaProducerSaslSecretAccessKey", "Secret AccessKey").show_when(MECHANISM, &["aws"]),
            Field::password("kafkaProducerSaslSessionToken", "Session Token").show_when(MECHANISM, &["aws"]),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let start = Instant::now();
        let msg = tokio::time::timeout(interval_deadline(&ctx.monitor), produce(&ctx.monitor))
            .await
            .map_err(|_| anyhow::anyhow!("Timeout"))??;
        Ok(CheckResult::up(msg, Some(elapsed_ms(start))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sasl_mapping() {
        assert!(sasl(&json!({"mechanism": "None"})).unwrap().is_none());
        assert!(matches!(
            sasl(&json!({"mechanism": "plain", "username": "u"})).unwrap(),
            Some(SaslConfig::Plain(_))
        ));
        assert!(matches!(
            sasl(&json!({"mechanism": "scram-sha-512"})).unwrap(),
            Some(SaslConfig::ScramSha512(_))
        ));
        assert!(
            sasl(&json!({"mechanism": "aws"}))
                .unwrap_err()
                .to_string()
                .contains("not supported")
        );
    }

    #[test]
    fn sasl_options_from_object_and_form_keys() {
        let mon = |config: Value| Monitor {
            config: config.as_object().cloned().unwrap_or_default(),
            ..Default::default()
        };
        // upstream stores the object as a JSON string
        let old = mon(
            json!({"kafkaProducerSaslOptions": "{\"mechanism\":\"plain\",\"username\":\"u\",\"password\":\"p\"}"}),
        );
        assert_eq!(
            sasl_options(&old),
            json!({"mechanism": "plain", "username": "u", "password": "p"})
        );
        let form = mon(json!({
            "kafkaProducerSaslOptions": {"mechanism": "None"},
            "kafkaProducerSaslMechanism": "scram-sha-256",
            "kafkaProducerSaslUsername": "u2",
            "kafkaProducerSaslPassword": "p2",
        }));
        assert_eq!(
            sasl_options(&form),
            json!({"mechanism": "scram-sha-256", "username": "u2", "password": "p2"})
        );
        assert_eq!(sasl_options(&mon(json!({}))), json!({}));
        assert!(sasl(&sasl_options(&mon(json!({})))).unwrap().is_none());
    }

    #[test]
    fn tls_config_builds() {
        assert!(tls_config().is_ok());
    }

    #[tokio::test]
    async fn unreachable_broker_rejects() {
        let mut config = ruptime_plugin::ruptime_core::JsonMap::new();
        config.insert("kafkaProducerBrokers".into(), json!("[\"127.0.0.1:1\"]"));
        config.insert("kafkaProducerTopic".into(), json!("test"));
        config.insert("kafkaProducerMessage".into(), json!("hi"));
        let m = Monitor {
            kind: "kafka-producer".into(),
            interval: 5,
            timeout: 1.0,
            config,
            ..Default::default()
        };
        let e = produce(&m).await.unwrap_err().to_string();
        assert!(e.starts_with("Error in producer connection"), "{e}");
    }
}
