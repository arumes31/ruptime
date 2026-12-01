//! Notification provider `Resend`. Upstream: server/notification-providers/resend.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Resend;

#[async_trait]
impl Notifier for Resend {
    fn id(&self) -> &'static str {
        "Resend"
    }
    fn name(&self) -> &'static str {
        "Resend"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'Resend' is not implemented yet")
    }
}
