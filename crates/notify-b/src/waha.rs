//! Notification provider `waha`. Upstream: server/notification-providers/waha.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Waha;

#[async_trait]
impl Notifier for Waha {
    fn id(&self) -> &'static str {
        "waha"
    }
    fn name(&self) -> &'static str {
        "waha"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'waha' is not implemented yet")
    }
}
