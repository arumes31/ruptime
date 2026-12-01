//! Notification provider `HomeAssistant`. Upstream: server/notification-providers/home-assistant.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct HomeAssistant;

#[async_trait]
impl Notifier for HomeAssistant {
    fn id(&self) -> &'static str {
        "HomeAssistant"
    }
    fn name(&self) -> &'static str {
        "HomeAssistant"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'HomeAssistant' is not implemented yet")
    }
}
