//! Notification provider `smsir`. Upstream: server/notification-providers/smsir.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Smsir;

#[async_trait]
impl Notifier for Smsir {
    fn id(&self) -> &'static str {
        "smsir"
    }
    fn name(&self) -> &'static str {
        "smsir"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'smsir' is not implemented yet")
    }
}
