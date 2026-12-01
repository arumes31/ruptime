//! Monitor type `tailscale-ping`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct TailscalePing;

#[async_trait]
impl MonitorType for TailscalePing {
    fn id(&self) -> &'static str {
        "tailscale-ping"
    }
    fn name(&self) -> &'static str {
        "Tailscale Ping"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'tailscale-ping' is not implemented yet")
    }
}
