//! Notification provider `bearsms`. Upstream: server/notification-providers/bearsms.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Bearsms;

#[async_trait]
impl Notifier for Bearsms {
    fn id(&self) -> &'static str {
        "bearsms"
    }
    fn name(&self) -> &'static str {
        "bearsms"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'bearsms' is not implemented yet")
    }
}
