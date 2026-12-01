//! Notification provider `TurboSMTP`. Upstream: server/notification-providers/turbosmtp.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Turbosmtp;

#[async_trait]
impl Notifier for Turbosmtp {
    fn id(&self) -> &'static str {
        "TurboSMTP"
    }
    fn name(&self) -> &'static str {
        "TurboSMTP"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'TurboSMTP' is not implemented yet")
    }
}
