//! Notification provider `CallMeBot`. Upstream: server/notification-providers/call-me-bot.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct CallMeBot;

#[async_trait]
impl Notifier for CallMeBot {
    fn id(&self) -> &'static str {
        "CallMeBot"
    }
    fn name(&self) -> &'static str {
        "CallMeBot"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'CallMeBot' is not implemented yet")
    }
}
