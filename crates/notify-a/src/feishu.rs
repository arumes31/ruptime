//! Notification provider `Feishu`. Upstream: server/notification-providers/feishu.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Feishu;

#[async_trait]
impl Notifier for Feishu {
    fn id(&self) -> &'static str {
        "Feishu"
    }
    fn name(&self) -> &'static str {
        "Feishu"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'Feishu' is not implemented yet")
    }
}
