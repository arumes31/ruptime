//! Notification provider `GrafanaOncall`. Upstream: server/notification-providers/grafana-oncall.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct GrafanaOncall;

#[async_trait]
impl Notifier for GrafanaOncall {
    fn id(&self) -> &'static str {
        "GrafanaOncall"
    }
    fn name(&self) -> &'static str {
        "GrafanaOncall"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'GrafanaOncall' is not implemented yet")
    }
}
