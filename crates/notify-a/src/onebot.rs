//! Notification provider `OneBot`. Upstream: server/notification-providers/onebot.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Onebot;

#[async_trait]
impl Notifier for Onebot {
    fn id(&self) -> &'static str {
        "OneBot"
    }
    fn name(&self) -> &'static str {
        "OneBot"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'OneBot' is not implemented yet")
    }
}
