//! Notification provider `SevenIO`. Upstream: server/notification-providers/sevenio.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Sevenio;

#[async_trait]
impl Notifier for Sevenio {
    fn id(&self) -> &'static str {
        "SevenIO"
    }
    fn name(&self) -> &'static str {
        "SevenIO"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'SevenIO' is not implemented yet")
    }
}
