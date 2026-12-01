//! Notification provider `ntfy`. Upstream: server/notification-providers/ntfy.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Ntfy;

#[async_trait]
impl Notifier for Ntfy {
    fn id(&self) -> &'static str {
        "ntfy"
    }
    fn name(&self) -> &'static str {
        "ntfy"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'ntfy' is not implemented yet")
    }
}
