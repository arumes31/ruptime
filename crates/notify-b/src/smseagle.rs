//! Notification provider `SMSEagle`. Upstream: server/notification-providers/smseagle.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Smseagle;

#[async_trait]
impl Notifier for Smseagle {
    fn id(&self) -> &'static str {
        "SMSEagle"
    }
    fn name(&self) -> &'static str {
        "SMSEagle"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'SMSEagle' is not implemented yet")
    }
}
