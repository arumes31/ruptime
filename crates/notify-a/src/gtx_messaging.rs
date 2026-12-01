//! Notification provider `gtxmessaging`. Upstream: server/notification-providers/gtx-messaging.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct GtxMessaging;

#[async_trait]
impl Notifier for GtxMessaging {
    fn id(&self) -> &'static str {
        "gtxmessaging"
    }
    fn name(&self) -> &'static str {
        "gtxmessaging"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'gtxmessaging' is not implemented yet")
    }
}
