//! Notification provider `ZohoCliq`. Upstream: server/notification-providers/zoho-cliq.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct ZohoCliq;

#[async_trait]
impl Notifier for ZohoCliq {
    fn id(&self) -> &'static str {
        "ZohoCliq"
    }
    fn name(&self) -> &'static str {
        "ZohoCliq"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'ZohoCliq' is not implemented yet")
    }
}
