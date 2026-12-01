//! Monitor type `json-query`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct JsonQuery;

#[async_trait]
impl MonitorType for JsonQuery {
    fn id(&self) -> &'static str {
        "json-query"
    }
    fn name(&self) -> &'static str {
        "HTTP(s) - Json Query"
    }
    fn common(&self) -> &'static [&'static str] {
        &["url"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'json-query' is not implemented yet")
    }
}
