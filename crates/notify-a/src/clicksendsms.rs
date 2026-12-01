//! Notification provider `clicksendsms`. Upstream: server/notification-providers/clicksendsms.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Clicksendsms;

#[async_trait]
impl Notifier for Clicksendsms {
    fn id(&self) -> &'static str {
        "clicksendsms"
    }
    fn name(&self) -> &'static str {
        "clicksendsms"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'clicksendsms' is not implemented yet")
    }
}
