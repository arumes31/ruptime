//! Notification provider `threema`. Upstream: server/notification-providers/threema.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Threema;

#[async_trait]
impl Notifier for Threema {
    fn id(&self) -> &'static str {
        "threema"
    }
    fn name(&self) -> &'static str {
        "threema"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'threema' is not implemented yet")
    }
}
