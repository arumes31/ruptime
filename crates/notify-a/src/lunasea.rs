//! Notification provider `lunasea`. Upstream: server/notification-providers/lunasea.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Lunasea;

#[async_trait]
impl Notifier for Lunasea {
    fn id(&self) -> &'static str {
        "lunasea"
    }
    fn name(&self) -> &'static str {
        "lunasea"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'lunasea' is not implemented yet")
    }
}
