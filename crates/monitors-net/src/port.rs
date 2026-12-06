//! Monitor type `port`. Upstream: `server/monitor-types/tcp.js` (tcp-ping, one attempt).
use std::time::{Duration, Instant};

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};

use crate::common;

pub struct Port;

/// tcp-ping's default per-attempt timeout.
const TCPING_TIMEOUT: Duration = Duration::from_secs(5);

/// Connect once; returns the connect time in whole milliseconds.
pub async fn tcping(host: &str, port: u16) -> anyhow::Result<f64> {
    let start = Instant::now();
    tokio::time::timeout(TCPING_TIMEOUT, tokio::net::TcpStream::connect((host, port))).await??;
    Ok(common::elapsed_ms(start))
}

#[async_trait]
impl MonitorType for Port {
    fn id(&self) -> &'static str {
        "port"
    }
    fn name(&self) -> &'static str {
        "TCP Port"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let host = common::hostname(&ctx.monitor)?;
        let port = ctx
            .monitor
            .port
            .and_then(|p| u16::try_from(p).ok())
            .ok_or_else(|| anyhow::anyhow!("Port is required"))?;
        let ms = tcping(host, port)
            .await
            .map_err(|_| anyhow::anyhow!("Connection failed"))?;
        Ok(CheckResult::up(
            format!("{} ms", common::js_number(ms)),
            Some(ms),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::ctx;

    // Ported from upstream test/backend-test/monitors/test-tcp.js
    #[tokio::test]
    async fn reachable_and_refused() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut c = ctx("port", "", serde_json::json!({}));
        c.monitor.hostname = Some("127.0.0.1".into());
        c.monitor.port = Some(i32::from(port));
        let r = Port.check(&c).await.unwrap();
        assert!(r.msg.ends_with(" ms"));
        drop(listener);
        assert_eq!(
            Port.check(&c).await.unwrap_err().to_string(),
            "Connection failed"
        );
    }
}
