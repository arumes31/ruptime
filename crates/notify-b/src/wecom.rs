//! Notification provider `WeCom`. Upstream: server/notification-providers/wecom.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Wecom;

#[async_trait]
impl Notifier for Wecom {
    fn id(&self) -> &'static str {
        "WeCom"
    }
    fn name(&self) -> &'static str {
        "WeCom"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'WeCom' is not implemented yet")
    }
}
