//! Notification provider `HeiiOnCall`. Upstream: server/notification-providers/heii-oncall.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct HeiiOncall;

#[async_trait]
impl Notifier for HeiiOncall {
    fn id(&self) -> &'static str {
        "HeiiOnCall"
    }
    fn name(&self) -> &'static str {
        "HeiiOnCall"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'HeiiOnCall' is not implemented yet")
    }
}
