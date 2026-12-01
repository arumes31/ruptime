//! Notification provider `Whatsapp360messenger`. Upstream: server/notification-providers/360messenger.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct P360messenger;

#[async_trait]
impl Notifier for P360messenger {
    fn id(&self) -> &'static str {
        "Whatsapp360messenger"
    }
    fn name(&self) -> &'static str {
        "Whatsapp360messenger"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'Whatsapp360messenger' is not implemented yet")
    }
}
