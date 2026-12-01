//! Notification provider `gorush`. Upstream: server/notification-providers/gorush.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Gorush;

#[async_trait]
impl Notifier for Gorush {
    fn id(&self) -> &'static str {
        "gorush"
    }
    fn name(&self) -> &'static str {
        "gorush"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'gorush' is not implemented yet")
    }
}
