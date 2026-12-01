//! Notification provider `MicrosoftGraph`. Upstream: server/notification-providers/microsoft-graph.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct MicrosoftGraph;

#[async_trait]
impl Notifier for MicrosoftGraph {
    fn id(&self) -> &'static str {
        "MicrosoftGraph"
    }
    fn name(&self) -> &'static str {
        "MicrosoftGraph"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'MicrosoftGraph' is not implemented yet")
    }
}
