//! Monitor type `sip-options`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct SipOptions;

#[async_trait]
impl MonitorType for SipOptions {
    fn id(&self) -> &'static str {
        "sip-options"
    }
    fn name(&self) -> &'static str {
        "SIP Options"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'sip-options' is not implemented yet")
    }
}
