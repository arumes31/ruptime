//! Notification provider `telegram`. Upstream: server/notification-providers/telegram.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Telegram;

#[async_trait]
impl Notifier for Telegram {
    fn id(&self) -> &'static str {
        "telegram"
    }
    fn name(&self) -> &'static str {
        "telegram"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'telegram' is not implemented yet")
    }
}
