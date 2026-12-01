//! Notification provider `egosms`. Upstream: server/notification-providers/egosms.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Egosms;

#[async_trait]
impl Notifier for Egosms {
    fn id(&self) -> &'static str {
        "egosms"
    }
    fn name(&self) -> &'static str {
        "egosms"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'egosms' is not implemented yet")
    }
}
