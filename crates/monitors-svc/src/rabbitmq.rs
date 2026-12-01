//! Monitor type `rabbitmq`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Rabbitmq;

#[async_trait]
impl MonitorType for Rabbitmq {
    fn id(&self) -> &'static str {
        "rabbitmq"
    }
    fn name(&self) -> &'static str {
        "RabbitMQ"
    }
    fn common(&self) -> &'static [&'static str] {
        &[]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'rabbitmq' is not implemented yet")
    }
}
