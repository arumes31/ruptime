//! Monitor type `mongodb`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Mongodb;

#[async_trait]
impl MonitorType for Mongodb {
    fn id(&self) -> &'static str {
        "mongodb"
    }
    fn name(&self) -> &'static str {
        "MongoDB"
    }
    fn common(&self) -> &'static [&'static str] {
        &[]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'mongodb' is not implemented yet")
    }
}
