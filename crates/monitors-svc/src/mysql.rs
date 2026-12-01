//! Monitor type `mysql`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Mysql;

#[async_trait]
impl MonitorType for Mysql {
    fn id(&self) -> &'static str {
        "mysql"
    }
    fn name(&self) -> &'static str {
        "MySQL/MariaDB"
    }
    fn common(&self) -> &'static [&'static str] {
        &[]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'mysql' is not implemented yet")
    }
}
