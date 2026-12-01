//! Notification provider `stackfield`. Upstream: server/notification-providers/stackfield.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Stackfield;

#[async_trait]
impl Notifier for Stackfield {
    fn id(&self) -> &'static str {
        "stackfield"
    }
    fn name(&self) -> &'static str {
        "stackfield"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'stackfield' is not implemented yet")
    }
}
