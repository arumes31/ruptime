//! Monitor type `steam`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Steam;

#[async_trait]
impl MonitorType for Steam {
    fn id(&self) -> &'static str {
        "steam"
    }
    fn name(&self) -> &'static str {
        "Steam Game Server"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'steam' is not implemented yet")
    }
}
