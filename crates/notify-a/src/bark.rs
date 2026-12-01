//! Notification provider `Bark`. Upstream: server/notification-providers/bark.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Bark;

#[async_trait]
impl Notifier for Bark {
    fn id(&self) -> &'static str {
        "Bark"
    }
    fn name(&self) -> &'static str {
        "Bark"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'Bark' is not implemented yet")
    }
}
