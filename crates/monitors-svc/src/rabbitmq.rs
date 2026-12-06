//! Monitor type `rabbitmq`. Upstream: server/monitor-types/rabbitmq.js.
use std::time::Duration;

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use serde_json::Value;

use crate::util::{cfg_json, cfg_str};

pub struct Rabbitmq;

fn nodes(v: Result<Value, serde_json::Error>) -> anyhow::Result<Vec<String>> {
    let Ok(Value::Array(items)) = v else {
        anyhow::bail!("Invalid RabbitMQ Nodes")
    };
    let nodes: Vec<String> = items
        .iter()
        .filter_map(Value::as_str)
        .map(String::from)
        .collect();
    if nodes.is_empty() {
        anyhow::bail!("No RabbitMQ nodes configured");
    }
    Ok(nodes)
}

async fn check_node(ctx: &CheckContext, base: &str) -> anyhow::Result<()> {
    let m = &ctx.monitor;
    // Keep any path of the base URL: "https://h/api" + "api/health/..." needs the trailing slash.
    let base = if base.ends_with('/') {
        base.to_string()
    } else {
        format!("{base}/")
    };
    let url = url::Url::parse(&base)?.join("api/health/checks/alarms/")?;
    let res = ctx
        .http
        .get(url)
        .header("Accept", "application/json")
        .basic_auth(
            cfg_str(m, "rabbitmqUsername"),
            Some(cfg_str(m, "rabbitmqPassword")),
        )
        .timeout(Duration::from_secs_f64((m.timeout + 10.0).max(1.0)))
        .send()
        .await
        .map_err(|e| {
            if e.is_timeout() {
                anyhow::anyhow!("Request timed out")
            } else {
                anyhow::anyhow!("{e}")
            }
        })?;
    let status = res.status();
    match status.as_u16() {
        200 => Ok(()),
        503 => {
            let body: Value = res.json().await.unwrap_or(Value::Null);
            anyhow::bail!(
                "{}",
                body.get("reason")
                    .and_then(Value::as_str)
                    .unwrap_or("undefined")
            )
        }
        _ => anyhow::bail!("Request failed with status code {}", status.as_u16()),
    }
}

#[async_trait]
impl MonitorType for Rabbitmq {
    fn id(&self) -> &'static str {
        "rabbitmq"
    }
    fn name(&self) -> &'static str {
        "RabbitMQ"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::json("rabbitmqNodes", "RabbitMQ Nodes")
                .required()
                .default_value(Value::Array(vec![]))
                .placeholder("[\"https://node1.rabbitmq.com:15672\"]")
                .help("Management API URLs of the nodes, including protocol and port, e.g. https://node1.rabbitmq.com:15672"),
            Field::text("rabbitmqUsername", "RabbitMQ Username").required(),
            Field::password("rabbitmqPassword", "RabbitMQ Password").required(),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let nodes = nodes(cfg_json(&ctx.monitor, "rabbitmqNodes"))?;
        let start = std::time::Instant::now();
        let mut errors = Vec::new();
        for (i, base) in nodes.iter().enumerate() {
            match check_node(ctx, base).await {
                Ok(()) => {
                    let msg = if nodes.len() == 1 {
                        "Node is reachable and there are no alerts in the cluster".to_string()
                    } else {
                        format!(
                            "One of the {} nodes is reachable and there are no alerts in the cluster",
                            nodes.len()
                        )
                    };
                    return Ok(CheckResult::up(msg, Some(crate::util::elapsed_ms(start))));
                }
                Err(e) => {
                    tracing::warn!(target: "rabbitmq", "Node {}: {e}", i + 1);
                    errors.push(format!("Node {}: {e}", i + 1));
                }
            }
        }
        anyhow::bail!(
            "All {} nodes failed because {}",
            errors.len(),
            errors.join("; ")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruptime_plugin::ruptime_core::Monitor;
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[test]
    fn node_parsing() {
        assert_eq!(
            nodes(Ok(json!("x"))).unwrap_err().to_string(),
            "Invalid RabbitMQ Nodes"
        );
        assert_eq!(
            nodes(Ok(json!([]))).unwrap_err().to_string(),
            "No RabbitMQ nodes configured"
        );
        assert_eq!(
            nodes(Ok(json!(["http://a"]))).unwrap(),
            vec!["http://a".to_string()]
        );
    }

    /// Minimal HTTP server answering every request with `status` and `body`.
    async fn serve(status: &'static str, body: &'static str) -> String {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        format!("http://{addr}")
    }

    fn ctx(nodes: Value) -> CheckContext {
        let mut config = ruptime_plugin::ruptime_core::JsonMap::new();
        config.insert("rabbitmqNodes".into(), Value::String(nodes.to_string()));
        CheckContext {
            monitor: Monitor {
                kind: "rabbitmq".into(),
                timeout: 2.0,
                config,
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

    #[tokio::test]
    async fn multi_node() {
        let ok = serve("200 OK", r#"{"status":"ok"}"#).await;
        let alarm = serve(
            "503 Service Unavailable",
            r#"{"status":"failed","reason":"There are alarms in effect in the cluster"}"#,
        )
        .await;
        let dead = "http://127.0.0.1:1".to_string();

        let r = Rabbitmq.check(&ctx(json!([ok.clone()]))).await.unwrap();
        assert_eq!(
            r.msg,
            "Node is reachable and there are no alerts in the cluster"
        );

        let r = Rabbitmq
            .check(&ctx(json!([dead.clone(), ok])))
            .await
            .unwrap();
        assert_eq!(
            r.msg,
            "One of the 2 nodes is reachable and there are no alerts in the cluster"
        );

        let e = Rabbitmq
            .check(&ctx(json!([dead, alarm])))
            .await
            .unwrap_err()
            .to_string();
        assert!(e.starts_with("All 2 nodes failed because Node 1: "), "{e}");
        assert!(
            e.ends_with("Node 2: There are alarms in effect in the cluster"),
            "{e}"
        );
    }
}
