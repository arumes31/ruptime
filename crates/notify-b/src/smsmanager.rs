//! Notification provider `SMSManager`. Upstream: server/notification-providers/smsmanager.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Smsmanager;

#[async_trait]
impl Notifier for Smsmanager {
    fn id(&self) -> &'static str {
        "SMSManager"
    }
    fn name(&self) -> &'static str {
        "SMSManager"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'SMSManager' is not implemented yet")
    }
}
