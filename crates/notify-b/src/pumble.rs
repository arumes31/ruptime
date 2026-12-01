//! Notification provider `pumble`. Upstream: server/notification-providers/pumble.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Pumble;

#[async_trait]
impl Notifier for Pumble {
    fn id(&self) -> &'static str {
        "pumble"
    }
    fn name(&self) -> &'static str {
        "pumble"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'pumble' is not implemented yet")
    }
}
