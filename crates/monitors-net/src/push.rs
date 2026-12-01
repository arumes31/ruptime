//! Monitor type `push`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Push;

#[async_trait]
impl MonitorType for Push {
    fn id(&self) -> &'static str {
        "push"
    }
    fn name(&self) -> &'static str {
        "Push"
    }
    fn common(&self) -> &'static [&'static str] {
        &[]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'push' is not implemented yet")
    }
}
