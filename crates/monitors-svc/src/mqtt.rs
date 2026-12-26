//! Monitor type `mqtt`. Upstream: server/monitor-types/mqtt.js.
use futures::future::ready;
use futures::{SinkExt, StreamExt, TryStreamExt};
use rumqttc::{
    AsyncClient, Broker, Event, MqttOptions, Packet, QoS, SubscribeReasonCode, TlsConfiguration,
    Transport,
};
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{ConditionVariable, Field, JsonMap, Monitor};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use serde_json::Value;
use tokio_tungstenite::tungstenite::{Message, client::IntoClientRequest};
use tokio_tungstenite::{Connector, connect_async_tls_with_config};
use tokio_util::io::{CopyToBytes, SinkWriter, StreamReader};

use crate::util::{
    cfg_str, has_conditions, interval_deadline, js_string, jsonata, string_number_var, string_var,
};

pub struct Mqtt;

#[derive(Debug, PartialEq)]
enum Scheme {
    Tcp,
    Tls,
    Ws,
    Wss,
}

/// Upstream URL building: default `mqtt://`, websocket path only for ws(s).
/// Returns (scheme, host, broker address for rumqttc).
fn broker(hostname: &str, port: u16, ws_path: &str) -> (Scheme, String) {
    let lower = hostname.to_ascii_lowercase();
    let (scheme, rest) = [
        ("mqtts://", Scheme::Tls),
        ("https://", Scheme::Tls),
        ("mqtt://", Scheme::Tcp),
        ("http://", Scheme::Tcp),
        ("wss://", Scheme::Wss),
        ("ws://", Scheme::Ws),
    ]
    .into_iter()
    .find(|(p, _)| lower.starts_with(p))
    .map_or((Scheme::Tcp, hostname), |(p, s)| (s, &hostname[p.len()..]));
    match scheme {
        Scheme::Ws | Scheme::Wss => {
            let path = if !ws_path.is_empty() && !ws_path.starts_with('/') {
                format!("/{ws_path}")
            } else {
                ws_path.to_string()
            };
            let proto = if scheme == Scheme::Ws { "ws" } else { "wss" };
            (scheme, format!("{proto}://{rest}:{port}{path}"))
        }
        _ => (scheme, rest.to_string()),
    }
}

/// The MQTT bytes of a WebSocket connection. rumqttc's own WebSocket support takes the pings of a broker or proxy
/// for MQTT data and then reports a closed connection.
async fn websocket(
    url: String,
    tls: Option<Connector>,
) -> std::io::Result<impl tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Sync + Unpin> {
    let connect = async {
        let mut request = url.into_client_request()?;
        let protocol = tokio_tungstenite::tungstenite::http::HeaderValue::from_static("mqtt");
        request
            .headers_mut()
            .insert("sec-websocket-protocol", protocol);
        connect_async_tls_with_config(request, None, true, tls).await
    };
    let (ws, _) = connect.await.map_err(std::io::Error::other)?;
    let (sink, stream) = ws.split();
    let data = stream
        .map_err(std::io::Error::other)
        .try_filter_map(|m| ready(Ok(matches!(m, Message::Binary(_)).then(|| m.into_data()))));
    let sink = sink
        .sink_map_err(std::io::Error::other)
        .with(|b| ready(Ok::<_, std::io::Error>(Message::Binary(b))));
    Ok(tokio::io::join(
        StreamReader::new(data),
        SinkWriter::new(CopyToBytes::new(sink)),
    ))
}

/// Connect, subscribe and wait for the first message: (topic, payload).
async fn receive(m: &Monitor, topic: &str) -> anyhow::Result<(String, String)> {
    let port = m
        .port
        .map_or(Ok(1883), u16::try_from)
        .map_err(|_| anyhow::anyhow!("Invalid port"))?;
    let (scheme, addr) = broker(
        m.hostname.as_deref().unwrap_or_default(),
        port,
        &cfg_str(m, "mqttWebsocketPath"),
    );
    let client_id = format!("ruptime_{:08x}", rand::random::<u32>());
    let mut opts = MqttOptions::new(client_id, Broker::tcp(addr.clone(), port));
    match scheme {
        Scheme::Tcp => {}
        Scheme::Tls => {
            opts.set_transport(Transport::try_tls_with_default_config()?);
        }
        Scheme::Ws | Scheme::Wss => {
            let tls = if scheme == Scheme::Wss
                && let TlsConfiguration::Rustls(tls) = TlsConfiguration::try_default_rustls()?
            {
                Some(Connector::Rustls(tls))
            } else {
                None
            };
            opts.set_socket_connector(move |_, _| websocket(addr.clone(), tls.clone()));
        }
    }
    let (user, pass) = (cfg_str(m, "mqttUsername"), cfg_str(m, "mqttPassword"));
    // A token as the user name has no password; an empty one is something else to the broker.
    if !pass.is_empty() {
        opts.set_credentials(user, pass);
    } else if !user.is_empty() {
        opts.set_username(user);
    }
    let (client, mut events) = AsyncClient::builder(opts).capacity(10).build();
    let wait = async {
        loop {
            match events.poll().await? {
                Event::Incoming(Packet::ConnAck(_)) => {
                    client
                        .subscribe(topic, QoS::AtMostOnce)
                        .await
                        .map_err(|_| anyhow::anyhow!("Cannot subscribe topic"))?;
                }
                Event::Incoming(Packet::SubAck(ack))
                    if ack
                        .return_codes
                        .iter()
                        .any(|c| matches!(c, SubscribeReasonCode::Failure)) =>
                {
                    anyhow::bail!("Cannot subscribe topic");
                }
                Event::Incoming(Packet::Publish(p)) => {
                    return Ok::<_, anyhow::Error>((
                        String::from_utf8_lossy(&p.topic).into_owned(),
                        String::from_utf8_lossy(&p.payload).into_owned(),
                    ));
                }
                _ => {}
            }
        }
    };
    let res = tokio::time::timeout(interval_deadline(m), wait).await;
    let _ = client.try_disconnect();
    res.map_err(|_| anyhow::anyhow!("Timeout, Message not received"))?
}

/// Everything after the message arrived (upstream `check` minus `mqttAsync`).
fn evaluate(m: &Monitor, topic: &str, message: &str) -> anyhow::Result<CheckResult> {
    let json_path = cfg_str(m, "jsonPath");
    if has_conditions(m) {
        let json_value = if json_path.is_empty() {
            None
        } else {
            serde_json::from_str::<Value>(message)
                .ok()
                .and_then(|v| jsonata(&json_path, &v).ok().flatten())
        };
        let mut vars = JsonMap::new();
        vars.insert("topic".into(), topic.into());
        vars.insert("message".into(), message.into());
        vars.insert(
            "json_value".into(),
            json_value
                .map_or_else(String::new, |v| js_string(&v))
                .into(),
        );
        // The engine evaluates `conditions` against `vars`.
        return Ok(CheckResult {
            vars,
            ..CheckResult::up(format!("Topic: {topic}; Message: {message}"), None)
        });
    }
    match cfg_str(m, "mqttCheckType").as_str() {
        "" | "keyword" => {
            if message.contains(&cfg_str(m, "mqttSuccessMessage")) {
                Ok(CheckResult::up(
                    format!("Topic: {topic}; Message: {message}"),
                    None,
                ))
            } else {
                anyhow::bail!(
                    "Message Mismatch - Topic: {}; Message: {message}",
                    cfg_str(m, "mqttTopic")
                )
            }
        }
        "json-query" => {
            let parsed: Value = serde_json::from_str(message)?;
            let result = jsonata(&json_path, &parsed)?;
            if result.as_ref().map(js_string).as_deref()
                == Some(cfg_str(m, "expectedValue").as_str())
            {
                Ok(CheckResult::up(
                    "Message received, expected value is found",
                    None,
                ))
            } else {
                anyhow::bail!(
                    "Message received but value is not equal to expected value, value was: [{}]",
                    result
                        .as_ref()
                        .map_or_else(|| "undefined".into(), js_string)
                )
            }
        }
        _ => anyhow::bail!("Unknown MQTT Check Type"),
    }
}

#[async_trait]
impl MonitorType for Mqtt {
    fn id(&self) -> &'static str {
        "mqtt"
    }
    fn name(&self) -> &'static str {
        "MQTT"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("mqttUsername", "MQTT Username"),
            Field::password("mqttPassword", "MQTT Password"),
            Field::text("mqttTopic", "MQTT Topic")
                .required()
                .help("Topic to subscribe to; + and # wildcards are allowed."),
            Field::text("mqttWebsocketPath", "MQTT WebSocket Path")
                .help("Only used when the hostname starts with ws:// or wss://, e.g. /mqtt"),
            Field::select(
                "mqttCheckType",
                "MQTT Check Type",
                &[("keyword", "Keyword"), ("json-query", "Json Query")],
            )
            .required()
            .default_value("keyword"),
            Field::text("mqttSuccessMessage", "MQTT Success Keyword")
                .show_when("mqttCheckType", &["keyword", ""])
                .help("The message must contain this keyword."),
            Field::text("jsonPath", "Json Query")
                .required()
                .show_when("mqttCheckType", &["json-query"])
                .help("JSONata expression applied to the message (also the condition variable json_value)."),
            Field::text("expectedValue", "Expected Value")
                .required()
                .show_when("mqttCheckType", &["json-query"]),
        ]
    }
    fn supports_conditions(&self) -> bool {
        true
    }
    fn condition_variables(&self) -> Vec<ConditionVariable> {
        vec![
            string_var("topic"),
            string_var("message"),
            string_number_var("json_value"),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let start = std::time::Instant::now();
        let (topic, message) = receive(&ctx.monitor, &cfg_str(&ctx.monitor, "mqttTopic")).await?;
        let mut r = evaluate(&ctx.monitor, &topic, &message)?;
        r.ping = Some(crate::util::elapsed_ms(start));
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mon(config: Value, conditions: Value) -> Monitor {
        Monitor {
            kind: "mqtt".into(),
            config: config.as_object().cloned().unwrap_or_default(),
            conditions,
            ..Default::default()
        }
    }

    #[test]
    fn broker_urls() {
        assert_eq!(
            broker("localhost", 1883, ""),
            (Scheme::Tcp, "localhost".into())
        );
        assert_eq!(broker("mqtts://h", 8883, ""), (Scheme::Tls, "h".into()));
        assert_eq!(
            broker("ws://h", 9001, "mqtt"),
            (Scheme::Ws, "ws://h:9001/mqtt".into())
        );
        assert_eq!(
            broker("wss://h", 443, "/ws"),
            (Scheme::Wss, "wss://h:443/ws".into())
        );
    }

    #[test]
    fn keyword_check() {
        let m = mon(
            json!({"mqttTopic": "test", "mqttSuccessMessage": "-> KEYWORD <-"}),
            json!([]),
        );
        assert_eq!(
            evaluate(&m, "test", "-> KEYWORD <-").unwrap().msg,
            "Topic: test; Message: -> KEYWORD <-"
        );
        assert_eq!(
            evaluate(&m, "test", "-> foo <-").unwrap_err().to_string(),
            "Message Mismatch - Topic: test; Message: -> foo <-"
        );
        let m = mon(json!({"mqttCheckType": "other"}), json!([]));
        assert_eq!(
            evaluate(&m, "t", "x").unwrap_err().to_string(),
            "Unknown MQTT Check Type"
        );
    }

    #[test]
    fn json_query_check() {
        let m = mon(
            json!({"mqttCheckType": "json-query", "jsonPath": "firstProp", "expectedValue": "present"}),
            json!([]),
        );
        assert_eq!(
            evaluate(&m, "t", r#"{"firstProp":"present"}"#).unwrap().msg,
            "Message received, expected value is found"
        );
        assert_eq!(
            evaluate(&m, "t", r#"{"other":1}"#).unwrap_err().to_string(),
            "Message received but value is not equal to expected value, value was: [undefined]"
        );
        assert_eq!(
            evaluate(&m, "t", r#"{"firstProp":"wrong"}"#)
                .unwrap_err()
                .to_string(),
            "Message received but value is not equal to expected value, value was: [wrong]"
        );
    }

    #[test]
    fn conditions_fill_vars() {
        let cond = json!([{"type": "expression", "andOr": "and", "variable": "message", "operator": "contains", "value": "x"}]);
        let m = mon(json!({"jsonPath": "a"}), cond);
        let r = evaluate(&m, "t/1", r#"{"a":5}"#).unwrap();
        assert_eq!(r.msg, r#"Topic: t/1; Message: {"a":5}"#);
        assert_eq!(r.vars.get("topic"), Some(&json!("t/1")));
        assert_eq!(r.vars.get("json_value"), Some(&json!("5")));
    }
}
