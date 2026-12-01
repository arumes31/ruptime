//! Monitor type `grpc-keyword`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct GrpcKeyword;

#[async_trait]
impl MonitorType for GrpcKeyword {
    fn id(&self) -> &'static str {
        "grpc-keyword"
    }
    fn name(&self) -> &'static str {
        "gRPC(s) - Keyword"
    }
    fn common(&self) -> &'static [&'static str] {
        &[]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'grpc-keyword' is not implemented yet")
    }
}
