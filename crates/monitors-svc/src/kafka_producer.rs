//! Monitor type `kafka-producer`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct KafkaProducer;

#[async_trait]
impl MonitorType for KafkaProducer {
    fn id(&self) -> &'static str {
        "kafka-producer"
    }
    fn name(&self) -> &'static str {
        "Kafka Producer"
    }
    fn common(&self) -> &'static [&'static str] {
        &[]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'kafka-producer' is not implemented yet")
    }
}
