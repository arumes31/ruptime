//! Notification provider `nextcloudtalk`. Upstream: server/notification-providers/nextcloudtalk.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Nextcloudtalk;

#[async_trait]
impl Notifier for Nextcloudtalk {
    fn id(&self) -> &'static str {
        "nextcloudtalk"
    }
    fn name(&self) -> &'static str {
        "nextcloudtalk"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'nextcloudtalk' is not implemented yet")
    }
}
