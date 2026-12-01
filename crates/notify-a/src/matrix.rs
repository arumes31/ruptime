//! Notification provider `matrix`. Upstream: server/notification-providers/matrix.js
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{Field, JsonMap};
use kuma_plugin::{Notifier, NotifyContext};

pub struct Matrix;

#[async_trait]
impl Notifier for Matrix {
    fn id(&self) -> &'static str {
        "matrix"
    }
    fn name(&self) -> &'static str {
        "matrix"
    }
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    async fn send(&self, _config: &JsonMap, _ctx: &NotifyContext) -> anyhow::Result<String> {
        // STUB
        anyhow::bail!("notification provider 'matrix' is not implemented yet")
    }
}
