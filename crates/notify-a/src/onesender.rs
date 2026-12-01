//! Notification provider `Onesender`. Upstream: server/notification-providers/onesender.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Onesender;

#[async_trait]
impl Notifier for Onesender {
    fn id(&self) -> &'static str {
        "Onesender"
    }
    fn name(&self) -> &'static str {
        "Onesender"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'Onesender' is not implemented yet")
    }
}
