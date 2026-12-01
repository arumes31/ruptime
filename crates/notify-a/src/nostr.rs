//! Notification provider `nostr`. Upstream: server/notification-providers/nostr.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Nostr;

#[async_trait]
impl Notifier for Nostr {
    fn id(&self) -> &'static str {
        "nostr"
    }
    fn name(&self) -> &'static str {
        "nostr"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'nostr' is not implemented yet")
    }
}
