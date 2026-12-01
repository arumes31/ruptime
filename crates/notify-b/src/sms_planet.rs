//! Notification provider `SMSPlanet`. Upstream: server/notification-providers/sms-planet.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct SmsPlanet;

#[async_trait]
impl Notifier for SmsPlanet {
    fn id(&self) -> &'static str {
        "SMSPlanet"
    }
    fn name(&self) -> &'static str {
        "SMSPlanet"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'SMSPlanet' is not implemented yet")
    }
}
