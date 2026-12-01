//! Monitor type `pm2`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Pm2;

#[async_trait]
impl MonitorType for Pm2 {
    fn id(&self) -> &'static str {
        "pm2"
    }
    fn name(&self) -> &'static str {
        "PM2"
    }
    fn common(&self) -> &'static [&'static str] {
        &[]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'pm2' is not implemented yet")
    }
}
