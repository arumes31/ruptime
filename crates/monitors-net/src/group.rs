//! Monitor type `group`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Group;

#[async_trait]
impl MonitorType for Group {
    fn id(&self) -> &'static str {
        "group"
    }
    fn name(&self) -> &'static str {
        "Group"
    }
    fn common(&self) -> &'static [&'static str] {
        &[]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'group' is not implemented yet")
    }
}
