//! Monitor type `port`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Port;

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
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'port' is not implemented yet")
    }
}
