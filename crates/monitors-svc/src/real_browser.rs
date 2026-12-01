//! Monitor type `real-browser`. Upstream reference: see port/MAP.md.
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::Field;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

pub struct RealBrowser;

#[async_trait]
impl MonitorType for RealBrowser {
    fn id(&self) -> &'static str {
        "real-browser"
    }
    fn name(&self) -> &'static str {
        "HTTP(s) - Browser Engine (Chrome/Chromium)"
    }
    fn common(&self) -> &'static [&'static str] {
        &["url"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn check(&self, _ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        // STUB
        anyhow::bail!("monitor type 'real-browser' is not implemented yet")
    }
}
