//! Notification provider `OpsiMate`. Upstream: server/notification-providers/opsimate.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Opsimate;

#[async_trait]
impl Notifier for Opsimate {
    fn id(&self) -> &'static str {
        "OpsiMate"
    }
    fn name(&self) -> &'static str {
        "OpsiMate"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'OpsiMate' is not implemented yet")
    }
}
