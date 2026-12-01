//! Notification provider `amootsms`. Upstream: server/notification-providers/amootsms.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Amootsms;

#[async_trait]
impl Notifier for Amootsms {
    fn id(&self) -> &'static str {
        "amootsms"
    }
    fn name(&self) -> &'static str {
        "amootsms"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'amootsms' is not implemented yet")
    }
}
