//! Monitor type `websocket-upgrade`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct WebsocketUpgrade;

#[async_trait]
impl MonitorType for WebsocketUpgrade {
    fn id(&self) -> &'static str {
        "websocket-upgrade"
    }
    fn name(&self) -> &'static str {
        "WebSocket Upgrade"
    }
    fn common(&self) -> &'static [&'static str] {
        &["url"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'websocket-upgrade' is not implemented yet")
    }
}
