//! Notification provider `GoogleChat`. Upstream: server/notification-providers/google-chat.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct GoogleChat;

#[async_trait]
impl Notifier for GoogleChat {
    fn id(&self) -> &'static str {
        "GoogleChat"
    }
    fn name(&self) -> &'static str {
        "GoogleChat"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'GoogleChat' is not implemented yet")
    }
}
