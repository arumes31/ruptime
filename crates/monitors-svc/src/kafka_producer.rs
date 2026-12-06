//! Monitor type `kafka-producer`. Upstream: server/model/monitor.js (kafka-producer branch),
//! server/util.ts `kafkaProducerAsync`.
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use rskafka::client::error::ProtocolError;
use rskafka::client::partition::{Compression, UnknownTopicHandling};
use rskafka::client::{
    ClientBuilder, Credentials, OauthBearerCredentials, OauthCallback, SaslConfig,
};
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
const SASL_KEYS: [(&str, &str); 8] = [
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
    ("kafkaProducerSaslRegion", "region"),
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
fn sasl(opts: &Value, brokers: &[String]) -> anyhow::Result<Option<SaslConfig>> {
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
        // kafkajs' `aws` mechanism; sent here the way AWS MSK accepts IAM credentials: OAUTHBEARER with
        // the token of aws-msk-iam-sasl-signer (authorizationIdentity has no place in it).
        "aws" => {
            let (key_id, secret, session) =
                (s("accessKeyId"), s("secretAccessKey"), s("sessionToken"));
            if key_id.is_empty() || secret.is_empty() {
                anyhow::bail!("Error in producer connection: AWS credentials can not be empty");
            }
            let region = Some(s("region"))
                .filter(|r| !r.is_empty())
                .or_else(|| brokers.iter().find_map(|b| msk_region(b)))
                .ok_or_else(|| {
                    anyhow::anyhow!("Error in producer connection: could not determine the AWS region from the broker hostnames; set AWS Region")
                })?;
            let callback: OauthCallback = Arc::new(move || {
                let token = msk_iam_token(&region, &key_id, &secret, &session, chrono::Utc::now());
                Box::pin(std::future::ready(token.map_err(Into::into)))
            });
            Some(SaslConfig::Oauthbearer(OauthBearerCredentials {
                callback,
                authz_id: None,
                bearer_kvs: vec![],
            }))
        }
        other => {
            anyhow::bail!("Error in producer connection: SASL mechanism '{other}' is not supported")
        }
    })
}

/// Region of an MSK broker address such as `b-1.c.x.c2.kafka.eu-west-1.amazonaws.com:9098`
/// (or `...kafka-serverless.<region>.amazonaws.com`).
fn msk_region(broker: &str) -> Option<String> {
    let host = broker.rsplit_once(':').map_or(broker, |(h, _)| h);
    let labels: Vec<&str> = host.split('.').collect();
    labels
        .windows(3)
        .find(|w| (w[0] == "kafka" || w[0] == "kafka-serverless") && w[2] == "amazonaws")
        .map(|w| w[1].to_string())
}

/// The AWS MSK IAM auth token, as aws-msk-iam-sasl-signer-python builds it: a SigV4 query-presigned
/// `GET https://kafka.<region>.amazonaws.com/?Action=kafka-cluster:Connect` (900 s), plus a
/// `User-Agent` parameter, base64url-encoded without padding.
fn msk_iam_token(
    region: &str,
    key_id: &str,
    secret: &str,
    session_token: &str,
    now: chrono::DateTime<chrono::Utc>,
) -> anyhow::Result<String> {
    use base64::Engine;
    use hmac::{Hmac, KeyInit, Mac};
    use sha2::{Digest, Sha256};
    fn enc(s: &str) -> String {
        s.bytes()
            .map(|b| match b {
                b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                    (b as char).to_string()
                }
                _ => format!("%{b:02X}"),
            })
            .collect()
    }
    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }
    fn mac(key: &[u8], data: &str) -> anyhow::Result<Vec<u8>> {
        let mut m = Hmac::<Sha256>::new_from_slice(key)?;
        m.update(data.as_bytes());
        Ok(m.finalize().into_bytes().to_vec())
    }
    let host = format!("kafka.{region}.amazonaws.com");
    let date = now.format("%Y%m%d").to_string();
    let amz_date = now.format("%Y%m%dT%H%M%SZ").to_string();
    let scope = format!("{date}/{region}/kafka-cluster/aws4_request");
    let mut params = vec![
        ("Action", "kafka-cluster:Connect".to_string()),
        ("X-Amz-Algorithm", "AWS4-HMAC-SHA256".into()),
        ("X-Amz-Credential", format!("{key_id}/{scope}")),
        ("X-Amz-Date", amz_date.clone()),
        ("X-Amz-Expires", "900".into()),
        ("X-Amz-SignedHeaders", "host".into()),
    ];
    if !session_token.is_empty() {
        params.push(("X-Amz-Security-Token", session_token.into()));
    }
    let join = |p: &[(&str, String)]| {
        p.iter()
            .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
            .collect::<Vec<_>>()
            .join("&")
    };
    // the URL keeps botocore's parameter order; the signature covers them sorted
    let url_query = join(&params);
    params.sort();
    let query = join(&params);
    let canonical = format!(
        "GET\n/\n{query}\nhost:{host}\n\nhost\n{}",
        hex(&Sha256::digest(b""))
    );
    let to_sign = format!(
        "AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n{}",
        hex(&Sha256::digest(canonical.as_bytes()))
    );
    let mut key = mac(format!("AWS4{secret}").as_bytes(), &date)?;
    for part in [region, "kafka-cluster", "aws4_request"] {
        key = mac(&key, part)?;
    }
    let signature = hex(&mac(&key, &to_sign)?);
    let url = format!(
        "https://{host}/?{url_query}&X-Amz-Signature={signature}&User-Agent={}",
        enc(&format!("ruptime/{}", env!("CARGO_PKG_VERSION")))
    );
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(url))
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
    let brokers = brokers(m)?;
    let mut builder = ClientBuilder::new(brokers.clone())
        .client_id(format!("ruptime/{}", env!("CARGO_PKG_VERSION")))
        // kafkajs `retry: { retries: 0 }`: give up quickly instead of retrying forever.
        .backoff_config(rskafka::BackoffConfig {
            deadline: Some(connect_timeout),
            ..Default::default()
        });
    if let Some(s) = sasl(&sasl_opts, &brokers)? {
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
                .help("Not used: ruptime authenticates to AWS MSK with IAM over OAUTHBEARER, which has no authorization identity."),
            Field::text("kafkaProducerSaslAccessKeyId", "AccessKey Id").show_when(MECHANISM, &["aws"]),
            Field::password("kafkaProducerSaslSecretAccessKey", "Secret AccessKey").show_when(MECHANISM, &["aws"]),
            Field::password("kafkaProducerSaslSessionToken", "Session Token").show_when(MECHANISM, &["aws"]),
            Field::text("kafkaProducerSaslRegion", "AWS Region")
                .show_when(MECHANISM, &["aws"])
                .placeholder("eu-west-1")
                .help("Empty: taken from the broker hostnames (…kafka.<region>.amazonaws.com)."),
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
        assert!(sasl(&json!({"mechanism": "None"}), &[]).unwrap().is_none());
        assert!(matches!(
            sasl(&json!({"mechanism": "plain", "username": "u"}), &[]).unwrap(),
            Some(SaslConfig::Plain(_))
        ));
        assert!(matches!(
            sasl(&json!({"mechanism": "scram-sha-512"}), &[]).unwrap(),
            Some(SaslConfig::ScramSha512(_))
        ));
        assert!(
            sasl(&json!({"mechanism": "aws"}), &[])
                .unwrap_err()
                .to_string()
                .contains("can not be empty")
        );
        let aws = json!({"mechanism": "aws", "accessKeyId": "k", "secretAccessKey": "s"});
        assert!(
            sasl(&aws, &["kafka.local:9092".into()])
                .unwrap_err()
                .to_string()
                .contains("AWS region")
        );
        let broker = "b-1.demo.abc123.c2.kafka.eu-west-1.amazonaws.com:9098".to_string();
        assert!(matches!(
            sasl(&aws, &[broker]).unwrap(),
            Some(SaslConfig::Oauthbearer(_))
        ));
    }

    #[test]
    fn msk_region_from_broker() {
        assert_eq!(
            msk_region("b-1.demo.abc123.c2.kafka.eu-west-1.amazonaws.com:9098").as_deref(),
            Some("eu-west-1")
        );
        assert_eq!(
            msk_region("boot-x.c1.kafka-serverless.us-east-2.amazonaws.com:9098").as_deref(),
            Some("us-east-2")
        );
        assert_eq!(msk_region("kafka1:9092"), None);
    }

    /// Vectors from aws-msk-iam-sasl-signer-python's construction (botocore `SigV4QueryAuth`, clock
    /// fixed at 2024-01-02T03:04:05Z, region eu-west-1); only the User-Agent value differs.
    #[test]
    fn msk_iam_token_matches_botocore() {
        use base64::Engine;
        let now = chrono::DateTime::parse_from_rfc3339("2024-01-02T03:04:05Z")
            .unwrap()
            .to_utc();
        let secret = "wJalrXUtnFEMI/K7MDENG+bPxRfiCYEXAMPLEKEY";
        let base = "https://kafka.eu-west-1.amazonaws.com/?Action=kafka-cluster%3AConnect&X-Amz-Algorithm=AWS4-HMAC-SHA256&X-Amz-Credential=AKIDEXAMPLE%2F20240102%2Feu-west-1%2Fkafka-cluster%2Faws4_request&X-Amz-Date=20240102T030405Z&X-Amz-Expires=900&X-Amz-SignedHeaders=host";
        for (session, rest) in [
            (
                "",
                "&X-Amz-Signature=8e46bd6787e09b7c58faaa04d36154378d4dfcda99f072994912d5e4d9a64b8e",
            ),
            (
                "FwoG/ZXIvYXdz+EBQaDA==",
                "&X-Amz-Security-Token=FwoG%2FZXIvYXdz%2BEBQaDA%3D%3D&X-Amz-Signature=fd144e000eab6e0fa3d53dd34bbfcffd138f870d887053028c5591db8810e51d",
            ),
        ] {
            let token = msk_iam_token("eu-west-1", "AKIDEXAMPLE", secret, session, now).unwrap();
            assert!(!token.contains('='));
            let url = String::from_utf8(
                base64::engine::general_purpose::URL_SAFE_NO_PAD
                    .decode(&token)
                    .unwrap(),
            )
            .unwrap();
            let expected = format!(
                "{base}{rest}&User-Agent=ruptime%2F{}",
                env!("CARGO_PKG_VERSION")
            );
            assert_eq!(url, expected);
        }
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
        assert!(sasl(&sasl_options(&mon(json!({}))), &[]).unwrap().is_none());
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
