//! Notification provider `Elks`. Upstream: server/notification-providers/46elks.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct P46elks;

#[async_trait]
impl Notifier for P46elks {
    fn id(&self) -> &'static str {
        "Elks"
    }
    fn name(&self) -> &'static str {
        "Elks"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'Elks' is not implemented yet")
    }
}
