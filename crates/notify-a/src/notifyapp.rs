//! Notification provider `notifyapp`. Upstream: server/notification-providers/notifyapp.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Notifyapp;

#[async_trait]
impl Notifier for Notifyapp {
    fn id(&self) -> &'static str {
        "notifyapp"
    }
    fn name(&self) -> &'static str {
        "notifyapp"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'notifyapp' is not implemented yet")
    }
}
