//! Notification provider `gotify`. Upstream: server/notification-providers/gotify.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Gotify;

#[async_trait]
impl Notifier for Gotify {
    fn id(&self) -> &'static str {
        "gotify"
    }
    fn name(&self) -> &'static str {
        "gotify"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'gotify' is not implemented yet")
    }
}
