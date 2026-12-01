//! Notification provider `FlashDuty`. Upstream: server/notification-providers/flashduty.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Flashduty;

#[async_trait]
impl Notifier for Flashduty {
    fn id(&self) -> &'static str {
        "FlashDuty"
    }
    fn name(&self) -> &'static str {
        "FlashDuty"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'FlashDuty' is not implemented yet")
    }
}
