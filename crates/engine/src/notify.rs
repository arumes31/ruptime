use std::borrow::Cow;
use std::sync::OnceLock;
use std::time::Duration;

use ruptime_core::Notification;
use ruptime_plugin::NotifyContext;
use ruptime_state::AppState;

/// Limit of one provider send, so a hung provider cannot hold up the beat or expiry loop.
const SEND_TIMEOUT: Duration = Duration::from_secs(60);

/// Client for env `notification_proxy` / `NOTIFICATION_PROXY` (upstream `getAxiosConfigWithProxy`).
/// `None` when unset; an invalid proxy URL is logged once and ignored.
fn proxy_client() -> Option<&'static reqwest::Client> {
    static CLIENT: OnceLock<Option<reqwest::Client>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            let env = ruptime_plugin::notify_util::notification_proxy()?;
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
    // Here rather than in every provider: none of them may pass on the login of a monitor URL.
    if let Some(m) = ctx.monitor.as_mut() {
        m.url = m
            .url
            .as_deref()
            .map(ruptime_plugin::notify_util::redact_url)
            .filter(|u| !u.is_empty());
    }
    let mut config = Cow::Borrowed(&n.config);
    if n.provider == "Webpush" {
        // VAPID keys live in settings, not in the notification row.
        for key in ["webpushPublicVapidKey", "webpushPrivateVapidKey"] {
            if let Some(v) = ruptime_state::get_setting(&state.db, key).await? {
                config.to_mut().insert(key.into(), v);
            }
        }
    }
    tokio::time::timeout(SEND_TIMEOUT, p.send(&config, &ctx))
        .await
        .map_err(|_| anyhow::anyhow!("Timeout"))?
}
