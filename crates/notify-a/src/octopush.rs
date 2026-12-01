//! Notification provider `octopush`. Upstream: server/notification-providers/octopush.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Octopush;

#[async_trait]
impl Notifier for Octopush {
    fn id(&self) -> &'static str {
        "octopush"
    }
    fn name(&self) -> &'static str {
        "octopush"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'octopush' is not implemented yet")
    }
}
