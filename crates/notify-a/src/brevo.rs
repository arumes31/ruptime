//! Notification provider `Brevo`. Upstream: server/notification-providers/brevo.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Brevo;

#[async_trait]
impl Notifier for Brevo {
    fn id(&self) -> &'static str {
        "Brevo"
    }
    fn name(&self) -> &'static str {
        "Brevo"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'Brevo' is not implemented yet")
    }
}
