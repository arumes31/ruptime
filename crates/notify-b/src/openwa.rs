//! Notification provider `openwa`. Upstream: server/notification-providers/openwa.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Openwa;

#[async_trait]
impl Notifier for Openwa {
    fn id(&self) -> &'static str {
        "openwa"
    }
    fn name(&self) -> &'static str {
        "openwa"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'openwa' is not implemented yet")
    }
}
