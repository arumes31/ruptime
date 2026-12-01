//! Notification provider `smsc`. Upstream: server/notification-providers/smsc.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Smsc;

#[async_trait]
impl Notifier for Smsc {
    fn id(&self) -> &'static str {
        "smsc"
    }
    fn name(&self) -> &'static str {
        "smsc"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'smsc' is not implemented yet")
    }
}
