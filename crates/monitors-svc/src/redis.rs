//! Monitor type `redis`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Redis;

#[async_trait]
impl MonitorType for Redis {
    fn id(&self) -> &'static str {
        "redis"
    }
    fn name(&self) -> &'static str {
        "Redis"
    }
    fn common(&self) -> &'static [&'static str] {
        &[]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'redis' is not implemented yet")
    }
}
