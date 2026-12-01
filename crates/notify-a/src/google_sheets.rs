//! Notification provider `GoogleSheets`. Upstream: server/notification-providers/google-sheets.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct GoogleSheets;

#[async_trait]
impl Notifier for GoogleSheets {
    fn id(&self) -> &'static str {
        "GoogleSheets"
    }
    fn name(&self) -> &'static str {
        "GoogleSheets"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'GoogleSheets' is not implemented yet")
    }
}
