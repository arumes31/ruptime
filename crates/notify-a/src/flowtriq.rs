//! Notification provider `Flowtriq`. Upstream: server/notification-providers/flowtriq.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Flowtriq;

#[async_trait]
impl Notifier for Flowtriq {
    fn id(&self) -> &'static str {
        "Flowtriq"
    }
    fn name(&self) -> &'static str {
        "Flowtriq"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'Flowtriq' is not implemented yet")
    }
}
