//! Notification provider `VK`. Upstream: server/notification-providers/vk.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Vk;

#[async_trait]
impl Notifier for Vk {
    fn id(&self) -> &'static str {
        "VK"
    }
    fn name(&self) -> &'static str {
        "VK"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'VK' is not implemented yet")
    }
}
