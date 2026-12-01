//! Notification provider `WPush`. Upstream: server/notification-providers/wpush.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Wpush;

#[async_trait]
impl Notifier for Wpush {
    fn id(&self) -> &'static str {
        "WPush"
    }
    fn name(&self) -> &'static str {
        "WPush"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'WPush' is not implemented yet")
    }
}
