//! Monitor type `ping`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Ping;

#[async_trait]
impl MonitorType for Ping {
    fn id(&self) -> &'static str {
        "ping"
    }
    fn name(&self) -> &'static str {
        "Ping"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'ping' is not implemented yet")
    }
}
