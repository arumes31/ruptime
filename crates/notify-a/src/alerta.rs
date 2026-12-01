//! Notification provider `alerta`. Upstream: server/notification-providers/alerta.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Alerta;

#[async_trait]
impl Notifier for Alerta {
    fn id(&self) -> &'static str {
        "alerta"
    }
    fn name(&self) -> &'static str {
        "alerta"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'alerta' is not implemented yet")
    }
}
