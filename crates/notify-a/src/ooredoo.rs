//! Notification provider `Ooredoo`. Upstream: server/notification-providers/ooredoo.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Ooredoo;

#[async_trait]
impl Notifier for Ooredoo {
    fn id(&self) -> &'static str {
        "Ooredoo"
    }
    fn name(&self) -> &'static str {
        "Ooredoo"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'Ooredoo' is not implemented yet")
    }
}
