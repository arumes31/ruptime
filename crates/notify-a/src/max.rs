//! Notification provider `max`. Upstream: server/notification-providers/max.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Max;

#[async_trait]
impl Notifier for Max {
    fn id(&self) -> &'static str {
        "max"
    }
    fn name(&self) -> &'static str {
        "max"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'max' is not implemented yet")
    }
}
