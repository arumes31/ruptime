//! Monitor type `system-service`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct SystemService;

#[async_trait]
impl MonitorType for SystemService {
    fn id(&self) -> &'static str {
        "system-service"
    }
    fn name(&self) -> &'static str {
        "System Service"
    }
    fn common(&self) -> &'static [&'static str] {
        &[]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'system-service' is not implemented yet")
    }
}
