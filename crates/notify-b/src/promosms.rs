//! Notification provider `promosms`. Upstream: server/notification-providers/promosms.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Promosms;

#[async_trait]
impl Notifier for Promosms {
    fn id(&self) -> &'static str {
        "promosms"
    }
    fn name(&self) -> &'static str {
        "promosms"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'promosms' is not implemented yet")
    }
}
