//! Notification provider `twilio`. Upstream: server/notification-providers/twilio.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Twilio;

#[async_trait]
impl Notifier for Twilio {
    fn id(&self) -> &'static str {
        "twilio"
    }
    fn name(&self) -> &'static str {
        "twilio"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'twilio' is not implemented yet")
    }
}
