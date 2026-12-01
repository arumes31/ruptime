//! Notification provider `Milky`. Upstream: server/notification-providers/milky.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Milky;

#[async_trait]
impl Notifier for Milky {
    fn id(&self) -> &'static str {
        "Milky"
    }
    fn name(&self) -> &'static str {
        "Milky"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'Milky' is not implemented yet")
    }
}
