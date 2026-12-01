use kuma_core::Notification;
use kuma_plugin::NotifyContext;
use kuma_state::AppState;

/// Send through the notification's provider.
pub async fn send(state: &AppState, n: &Notification, ctx: NotifyContext) -> anyhow::Result<String> {
    let p = state.notifiers.get(&n.provider).ok_or_else(|| anyhow::anyhow!("unknown provider {}", n.provider))?;
    p.send(&n.config, &ctx).await
}
