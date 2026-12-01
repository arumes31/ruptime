//! Notification provider `webhook`. Upstream: server/notification-providers/webhook.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Webhook;

#[async_trait]
impl Notifier for Webhook {
    fn id(&self) -> &'static str {
        "webhook"
    }
    fn name(&self) -> &'static str {
        "webhook"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'webhook' is not implemented yet")
    }
}
