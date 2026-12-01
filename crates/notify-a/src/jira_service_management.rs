//! Notification provider `JiraServiceManagement`. Upstream: server/notification-providers/jira-service-management.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct JiraServiceManagement;

#[async_trait]
impl Notifier for JiraServiceManagement {
    fn id(&self) -> &'static str {
        "JiraServiceManagement"
    }
    fn name(&self) -> &'static str {
        "JiraServiceManagement"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'JiraServiceManagement' is not implemented yet")
    }
}
