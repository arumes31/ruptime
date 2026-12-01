//! Notification provider `ServerChan`. Upstream: server/notification-providers/serverchan.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Serverchan;

#[async_trait]
impl Notifier for Serverchan {
    fn id(&self) -> &'static str {
        "ServerChan"
    }
    fn name(&self) -> &'static str {
        "ServerChan"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'ServerChan' is not implemented yet")
    }
}
