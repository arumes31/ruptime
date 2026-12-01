//! Notification provider `teams`. Upstream: server/notification-providers/teams.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Teams;

#[async_trait]
impl Notifier for Teams {
    fn id(&self) -> &'static str {
        "teams"
    }
    fn name(&self) -> &'static str {
        "teams"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'teams' is not implemented yet")
    }
}
