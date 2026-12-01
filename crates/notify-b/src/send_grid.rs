//! Notification provider `SendGrid`. Upstream: server/notification-providers/send-grid.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct SendGrid;

#[async_trait]
impl Notifier for SendGrid {
    fn id(&self) -> &'static str {
        "SendGrid"
    }
    fn name(&self) -> &'static str {
        "SendGrid"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'SendGrid' is not implemented yet")
    }
}
