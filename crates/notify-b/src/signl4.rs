//! Notification provider `SIGNL4`. Upstream: server/notification-providers/signl4.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Signl4;

#[async_trait]
impl Notifier for Signl4 {
    fn id(&self) -> &'static str {
        "SIGNL4"
    }
    fn name(&self) -> &'static str {
        "SIGNL4"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'SIGNL4' is not implemented yet")
    }
}
