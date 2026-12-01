//! Monitor type `sqlserver`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Sqlserver;

#[async_trait]
impl MonitorType for Sqlserver {
    fn id(&self) -> &'static str {
        "sqlserver"
    }
    fn name(&self) -> &'static str {
        "Microsoft SQL Server"
    }
    fn common(&self) -> &'static [&'static str] {
        &[]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'sqlserver' is not implemented yet")
    }
}
