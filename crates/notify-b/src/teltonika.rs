//! Notification provider `Teltonika`. Upstream: server/notification-providers/teltonika.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Teltonika;

#[async_trait]
impl Notifier for Teltonika {
    fn id(&self) -> &'static str {
        "Teltonika"
    }
    fn name(&self) -> &'static str {
        "Teltonika"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'Teltonika' is not implemented yet")
    }
}
