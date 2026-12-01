//! Monitor type `mqtt`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Mqtt;

#[async_trait]
impl MonitorType for Mqtt {
    fn id(&self) -> &'static str {
        "mqtt"
    }
    fn name(&self) -> &'static str {
        "MQTT"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'mqtt' is not implemented yet")
    }
}
