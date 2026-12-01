//! Notification provider `pinglet`. Upstream: server/notification-providers/pinglet.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Pinglet;

#[async_trait]
impl Notifier for Pinglet {
    fn id(&self) -> &'static str {
        "pinglet"
    }
    fn name(&self) -> &'static str {
        "pinglet"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'pinglet' is not implemented yet")
    }
}
