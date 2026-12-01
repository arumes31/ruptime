//! Notification provider `pushy`. Upstream: server/notification-providers/pushy.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Pushy;

#[async_trait]
impl Notifier for Pushy {
    fn id(&self) -> &'static str {
        "pushy"
    }
    fn name(&self) -> &'static str {
        "pushy"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'pushy' is not implemented yet")
    }
}
