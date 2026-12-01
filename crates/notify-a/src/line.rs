//! Notification provider `line`. Upstream: server/notification-providers/line.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Line;

#[async_trait]
impl Notifier for Line {
    fn id(&self) -> &'static str {
        "line"
    }
    fn name(&self) -> &'static str {
        "line"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'line' is not implemented yet")
    }
}
