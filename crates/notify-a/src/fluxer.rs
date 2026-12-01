//! Notification provider `fluxer`. Upstream: server/notification-providers/fluxer.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Fluxer;

#[async_trait]
impl Notifier for Fluxer {
    fn id(&self) -> &'static str {
        "fluxer"
    }
    fn name(&self) -> &'static str {
        "fluxer"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'fluxer' is not implemented yet")
    }
}
