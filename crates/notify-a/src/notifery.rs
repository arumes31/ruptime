//! Notification provider `notifery`. Upstream: server/notification-providers/notifery.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Notifery;

#[async_trait]
impl Notifier for Notifery {
    fn id(&self) -> &'static str {
        "notifery"
    }
    fn name(&self) -> &'static str {
        "notifery"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'notifery' is not implemented yet")
    }
}
