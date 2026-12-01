//! Notification provider `GoAlert`. Upstream: server/notification-providers/goalert.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Goalert;

#[async_trait]
impl Notifier for Goalert {
    fn id(&self) -> &'static str {
        "GoAlert"
    }
    fn name(&self) -> &'static str {
        "GoAlert"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'GoAlert' is not implemented yet")
    }
}
