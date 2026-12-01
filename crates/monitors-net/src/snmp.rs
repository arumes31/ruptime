//! Monitor type `snmp`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Snmp;

#[async_trait]
impl MonitorType for Snmp {
    fn id(&self) -> &'static str {
        "snmp"
    }
    fn name(&self) -> &'static str {
        "SNMP"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'snmp' is not implemented yet")
    }
}
