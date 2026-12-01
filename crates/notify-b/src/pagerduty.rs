//! Notification provider `PagerDuty`. Upstream: server/notification-providers/pagerduty.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Pagerduty;

#[async_trait]
impl Notifier for Pagerduty {
    fn id(&self) -> &'static str {
        "PagerDuty"
    }
    fn name(&self) -> &'static str {
        "PagerDuty"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'PagerDuty' is not implemented yet")
    }
}
