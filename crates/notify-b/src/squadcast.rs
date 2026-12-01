//! Notification provider `squadcast`. Upstream: server/notification-providers/squadcast.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Squadcast;

#[async_trait]
impl Notifier for Squadcast {
    fn id(&self) -> &'static str {
        "squadcast"
    }
    fn name(&self) -> &'static str {
        "squadcast"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'squadcast' is not implemented yet")
    }
}
