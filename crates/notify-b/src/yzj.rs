//! Notification provider `YZJ`. Upstream: server/notification-providers/yzj.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Yzj;

#[async_trait]
impl Notifier for Yzj {
    fn id(&self) -> &'static str {
        "YZJ"
    }
    fn name(&self) -> &'static str {
        "YZJ"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'YZJ' is not implemented yet")
    }
}
