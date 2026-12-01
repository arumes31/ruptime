//! Notification provider `whapi`. Upstream: server/notification-providers/whapi.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Whapi;

#[async_trait]
impl Notifier for Whapi {
    fn id(&self) -> &'static str {
        "whapi"
    }
    fn name(&self) -> &'static str {
        "whapi"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'whapi' is not implemented yet")
    }
}
