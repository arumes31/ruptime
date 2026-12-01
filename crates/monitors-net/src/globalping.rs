//! Monitor type `globalping`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Globalping;

#[async_trait]
impl MonitorType for Globalping {
    fn id(&self) -> &'static str {
        "globalping"
    }
    fn name(&self) -> &'static str {
        "Globalping"
    }
    fn common(&self) -> &'static [&'static str] {
        &["url", "hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'globalping' is not implemented yet")
    }
}
