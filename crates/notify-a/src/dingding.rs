//! Notification provider `DingDing`. Upstream: server/notification-providers/dingding.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Dingding;

#[async_trait]
impl Notifier for Dingding {
    fn id(&self) -> &'static str {
        "DingDing"
    }
    fn name(&self) -> &'static str {
        "DingDing"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'DingDing' is not implemented yet")
    }
}
