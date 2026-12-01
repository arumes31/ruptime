//! Notification provider `Indigo`. Upstream: server/notification-providers/indigo.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Indigo;

#[async_trait]
impl Notifier for Indigo {
    fn id(&self) -> &'static str {
        "Indigo"
    }
    fn name(&self) -> &'static str {
        "Indigo"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'Indigo' is not implemented yet")
    }
}
