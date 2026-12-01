//! Notification provider `Splunk`. Upstream: server/notification-providers/splunk.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Splunk;

#[async_trait]
impl Notifier for Splunk {
    fn id(&self) -> &'static str {
        "Splunk"
    }
    fn name(&self) -> &'static str {
        "Splunk"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'Splunk' is not implemented yet")
    }
}
