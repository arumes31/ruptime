//! Notification provider `SMSGateway`. Upstream: server/notification-providers/sms-gateway.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct SmsGateway;

#[async_trait]
impl Notifier for SmsGateway {
    fn id(&self) -> &'static str {
        "SMSGateway"
    }
    fn name(&self) -> &'static str {
        "SMSGateway"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'SMSGateway' is not implemented yet")
    }
}
