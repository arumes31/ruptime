//! Notification provider `signalgrid`. Upstream: server/notification-providers/signalgrid.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Signalgrid;

#[async_trait]
impl Notifier for Signalgrid {
    fn id(&self) -> &'static str {
        "signalgrid"
    }
    fn name(&self) -> &'static str {
        "signalgrid"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'signalgrid' is not implemented yet")
    }
}
