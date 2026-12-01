//! Monitor type `ntp`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Ntp;

#[async_trait]
impl MonitorType for Ntp {
    fn id(&self) -> &'static str {
        "ntp"
    }
    fn name(&self) -> &'static str {
        "NTP"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'ntp' is not implemented yet")
    }
}
