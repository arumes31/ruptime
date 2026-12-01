//! Notification provider `FreeMobile`. Upstream: server/notification-providers/freemobile.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Freemobile;

#[async_trait]
impl Notifier for Freemobile {
    fn id(&self) -> &'static str {
        "FreeMobile"
    }
    fn name(&self) -> &'static str {
        "FreeMobile"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'FreeMobile' is not implemented yet")
    }
}
