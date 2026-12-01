//! Notification provider `plivo`. Upstream: server/notification-providers/plivo.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Plivo;

#[async_trait]
impl Notifier for Plivo {
    fn id(&self) -> &'static str {
        "plivo"
    }
    fn name(&self) -> &'static str {
        "plivo"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'plivo' is not implemented yet")
    }
}
