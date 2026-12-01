//! Notification provider `kwtsms`. Upstream: server/notification-providers/kwtsms.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Kwtsms;

#[async_trait]
impl Notifier for Kwtsms {
    fn id(&self) -> &'static str {
        "kwtsms"
    }
    fn name(&self) -> &'static str {
        "kwtsms"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'kwtsms' is not implemented yet")
    }
}
