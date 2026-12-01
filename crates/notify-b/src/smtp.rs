//! Notification provider `smtp`. Upstream: server/notification-providers/smtp.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Smtp;

#[async_trait]
impl Notifier for Smtp {
    fn id(&self) -> &'static str {
        "smtp"
    }
    fn name(&self) -> &'static str {
        "smtp"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'smtp' is not implemented yet")
    }
}
