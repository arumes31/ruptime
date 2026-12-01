//! Notification provider `Kook`. Upstream: server/notification-providers/kook.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Kook;

#[async_trait]
impl Notifier for Kook {
    fn id(&self) -> &'static str {
        "Kook"
    }
    fn name(&self) -> &'static str {
        "Kook"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'Kook' is not implemented yet")
    }
}
