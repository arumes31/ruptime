//! Monitor type `http`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct Http;

#[async_trait]
impl MonitorType for Http {
    fn id(&self) -> &'static str {
        "http"
    }
    fn name(&self) -> &'static str {
        "HTTP(s)"
    }
    fn common(&self) -> &'static [&'static str] {
        &["url"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'http' is not implemented yet")
    }
}
