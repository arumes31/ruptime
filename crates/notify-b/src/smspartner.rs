//! Notification provider `SMSPartner`. Upstream: server/notification-providers/smspartner.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Smspartner;

#[async_trait]
impl Notifier for Smspartner {
    fn id(&self) -> &'static str {
        "SMSPartner"
    }
    fn name(&self) -> &'static str {
        "SMSPartner"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'SMSPartner' is not implemented yet")
    }
}
