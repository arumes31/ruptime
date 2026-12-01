//! Notification provider `Bitrix24`. Upstream: server/notification-providers/bitrix24.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Bitrix24;

#[async_trait]
impl Notifier for Bitrix24 {
    fn id(&self) -> &'static str {
        "Bitrix24"
    }
    fn name(&self) -> &'static str {
        "Bitrix24"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'Bitrix24' is not implemented yet")
    }
}
