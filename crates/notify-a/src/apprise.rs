//! Notification provider `apprise`. Upstream: server/notification-providers/apprise.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Apprise;

#[async_trait]
impl Notifier for Apprise {
    fn id(&self) -> &'static str {
        "apprise"
    }
    fn name(&self) -> &'static str {
        "apprise"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'apprise' is not implemented yet")
    }
}
