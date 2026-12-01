//! Monitor type `radius`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Radius;

#[async_trait]
impl MonitorType for Radius {
    fn id(&self) -> &'static str {
        "radius"
    }
    fn name(&self) -> &'static str {
        "Radius"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'radius' is not implemented yet")
    }
}
