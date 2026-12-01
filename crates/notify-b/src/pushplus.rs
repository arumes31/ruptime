//! Notification provider `PushPlus`. Upstream: server/notification-providers/pushplus.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Pushplus;

#[async_trait]
impl Notifier for Pushplus {
    fn id(&self) -> &'static str {
        "PushPlus"
    }
    fn name(&self) -> &'static str {
        "PushPlus"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'PushPlus' is not implemented yet")
    }
}
