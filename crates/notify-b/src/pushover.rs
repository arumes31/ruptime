//! Notification provider `pushover`. Upstream: server/notification-providers/pushover.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Pushover;

#[async_trait]
impl Notifier for Pushover {
    fn id(&self) -> &'static str {
        "pushover"
    }
    fn name(&self) -> &'static str {
        "pushover"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'pushover' is not implemented yet")
    }
}
