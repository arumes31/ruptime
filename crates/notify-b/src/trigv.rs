//! Notification provider `trigv`. Upstream: server/notification-providers/trigv.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Trigv;

#[async_trait]
impl Notifier for Trigv {
    fn id(&self) -> &'static str {
        "trigv"
    }
    fn name(&self) -> &'static str {
        "trigv"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'trigv' is not implemented yet")
    }
}
