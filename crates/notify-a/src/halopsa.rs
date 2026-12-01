//! Notification provider `HaloPSA`. Upstream: server/notification-providers/HaloPSA.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct HaloPSA;

#[async_trait]
impl Notifier for HaloPSA {
    fn id(&self) -> &'static str {
        "HaloPSA"
    }
    fn name(&self) -> &'static str {
        "HaloPSA"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'HaloPSA' is not implemented yet")
    }
}
