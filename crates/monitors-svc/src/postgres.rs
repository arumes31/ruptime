//! Monitor type `postgres`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Postgres;

#[async_trait]
impl MonitorType for Postgres {
    fn id(&self) -> &'static str {
        "postgres"
    }
    fn name(&self) -> &'static str {
        "PostgreSQL"
    }
    fn common(&self) -> &'static [&'static str] {
        &[]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'postgres' is not implemented yet")
    }
}
