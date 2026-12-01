//! Notification provider `PushDeer`. Upstream: server/notification-providers/pushdeer.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Pushdeer;

#[async_trait]
impl Notifier for Pushdeer {
    fn id(&self) -> &'static str {
        "PushDeer"
    }
    fn name(&self) -> &'static str {
        "PushDeer"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'PushDeer' is not implemented yet")
    }
}
