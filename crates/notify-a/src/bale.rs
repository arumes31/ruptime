//! Notification provider `bale`. Upstream: server/notification-providers/bale.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Bale;

#[async_trait]
impl Notifier for Bale {
    fn id(&self) -> &'static str {
        "bale"
    }
    fn name(&self) -> &'static str {
        "bale"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'bale' is not implemented yet")
    }
}
