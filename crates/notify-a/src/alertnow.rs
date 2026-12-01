//! Notification provider `AlertNow`. Upstream: server/notification-providers/alertnow.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Alertnow;

#[async_trait]
impl Notifier for Alertnow {
    fn id(&self) -> &'static str {
        "AlertNow"
    }
    fn name(&self) -> &'static str {
        "AlertNow"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'AlertNow' is not implemented yet")
    }
}
