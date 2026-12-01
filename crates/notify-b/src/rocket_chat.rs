//! Notification provider `rocket.chat`. Upstream: server/notification-providers/rocket-chat.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct RocketChat;

#[async_trait]
impl Notifier for RocketChat {
    fn id(&self) -> &'static str {
        "rocket.chat"
    }
    fn name(&self) -> &'static str {
        "rocket.chat"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'rocket.chat' is not implemented yet")
    }
}
