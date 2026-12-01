//! Notification provider `evolution`. Upstream: server/notification-providers/evolution.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Evolution;

#[async_trait]
impl Notifier for Evolution {
    fn id(&self) -> &'static str {
        "evolution"
    }
    fn name(&self) -> &'static str {
        "evolution"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'evolution' is not implemented yet")
    }
}
