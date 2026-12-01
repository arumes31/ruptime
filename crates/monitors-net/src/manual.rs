//! Monitor type `manual`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Manual;

#[async_trait]
impl MonitorType for Manual {
    fn id(&self) -> &'static str {
        "manual"
    }
    fn name(&self) -> &'static str {
        "Manual"
    }
    fn common(&self) -> &'static [&'static str] {
        &[]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'manual' is not implemented yet")
    }
}
