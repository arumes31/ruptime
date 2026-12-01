//! Notification provider `signal`. Upstream: server/notification-providers/signal.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Signal;

#[async_trait]
impl Notifier for Signal {
    fn id(&self) -> &'static str {
        "signal"
    }
    fn name(&self) -> &'static str {
        "signal"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'signal' is not implemented yet")
    }
}
