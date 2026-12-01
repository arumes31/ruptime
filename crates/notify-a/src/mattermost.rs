//! Notification provider `mattermost`. Upstream: server/notification-providers/mattermost.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Mattermost;

#[async_trait]
impl Notifier for Mattermost {
    fn id(&self) -> &'static str {
        "mattermost"
    }
    fn name(&self) -> &'static str {
        "mattermost"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'mattermost' is not implemented yet")
    }
}
