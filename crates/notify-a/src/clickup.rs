//! Notification provider `ClickUp`. Upstream: server/notification-providers/clickup.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Clickup;

#[async_trait]
impl Notifier for Clickup {
    fn id(&self) -> &'static str {
        "ClickUp"
    }
    fn name(&self) -> &'static str {
        "ClickUp"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'ClickUp' is not implemented yet")
    }
}
