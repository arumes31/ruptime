//! Notification provider `pushbullet`. Upstream: server/notification-providers/pushbullet.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Pushbullet;

#[async_trait]
impl Notifier for Pushbullet {
    fn id(&self) -> &'static str {
        "pushbullet"
    }
    fn name(&self) -> &'static str {
        "pushbullet"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'pushbullet' is not implemented yet")
    }
}
