use std::sync::OnceLock;

use ruptime_core::Notification;
use ruptime_plugin::NotifyContext;
use ruptime_state::AppState;

/// Client for env `notification_proxy` / `NOTIFICATION_PROXY` (upstream `getAxiosConfigWithProxy`).
/// `None` when unset; an invalid proxy URL is logged once and ignored.
fn proxy_client() -> Option<&'static reqwest::Client> {
    static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            let env = std::env::var("notification_proxy")
                .or_else(|_| std::env::var("NOTIFICATION_PROXY"))
                .ok()?;
            let env = env
                .strip_prefix("socks://")
                .map(|rest| format!("socks5://{rest}"))
                .unwrap_or(env);
            match reqwest::Proxy::all(&env)
                .and_then(|p| reqwest::Client::builder().proxy(p).build())
            {
                Ok(c) => Some(c),
                Err(e) => {
                    tracing::error!("NOTIFICATION_PROXY is invalid, sending without proxy: {e}");
                    None
                }
            }
        })
        .as_ref()
}

/// Send through the notification's provider.
pub async fn send(
    state: &AppState,
    n: &Notification,
    mut ctx: NotifyContext,
) -> anyhow::Result<String> {
    let p = state
        .notifiers
        .get(&n.provider)
        .ok_or_else(|| anyhow::anyhow!("unknown provider {}", n.provider))?;
    if let Some(c) = proxy_client() {
        ctx.http = c.clone();
    }
    if n.provider == "Webpush" {
        // VAPID keys live in settings, not in the notification row.
        let mut config = n.config.clone();
        for key in ["webpushPublicVapidKey", "webpushPrivateVapidKey"] {
            if let Some(v) = ruptime_state::get_setting(&state.db, key).await? {
                config.insert(key.into(), v);
            }
        }
        return p.send(&config, &ctx).await;
    }
    p.send(&n.config, &ctx).await
}
