//! Notification provider `PushByTechulus`. Upstream: server/notification-providers/techulus-push.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct TechulusPush;

#[async_trait]
impl Notifier for TechulusPush {
    fn id(&self) -> &'static str {
        "PushByTechulus"
    }
    fn name(&self) -> &'static str {
        "PushByTechulus"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'PushByTechulus' is not implemented yet")
    }
}
