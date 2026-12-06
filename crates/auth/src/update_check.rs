//! Update check (upstream server/check-version.js): while setting `checkUpdate` is not false, fetch the
//! latest release every 48 h. Our source is the GitHub releases API instead of uptime.kuma.pet/version.
use std::sync::RwLock;
use std::time::Duration;

use serde_json::Value;
use sqlx::PgPool;
use tokio::sync::Notify;

const INTERVAL: Duration = Duration::from_secs(48 * 3600);
const LATEST_URL: &str = "https://api.github.com/repos/arumes31/ruptime/releases/latest";

static LATEST: RwLock<Option<String>> = RwLock::new(None);
static WAKE: Notify = Notify::const_new();

/// The latest released version, once a check has succeeded.
pub fn latest_version() -> Option<String> {
    LATEST.read().ok().and_then(|v| v.clone())
}

/// Re-check now (upstream enableCheckUpdate restarts the interval when `checkUpdate` is saved).
pub(crate) fn wake() {
    WAKE.notify_one();
}

/// Background task; runs until the process exits.
pub async fn run(db: PgPool, http: reqwest::Client) {
    loop {
        check(&db, &http).await;
        tokio::select! {
            () = tokio::time::sleep(INTERVAL) => {}
            () = WAKE.notified() => {}
        }
    }
}

async fn check(db: &PgPool, http: &reqwest::Client) {
    match ruptime_state::get_setting(db, "checkUpdate").await {
        Ok(Some(Value::Bool(false))) => return,
        Ok(_) => {}
        Err(e) => {
            tracing::debug!(target: "update-checker", "cannot read checkUpdate: {e}");
            return;
        }
    }
    tracing::debug!(target: "update-checker", "Retrieving latest versions");
    match fetch_latest(http, LATEST_URL).await {
        Ok(v) => {
            if let Ok(mut l) = LATEST.write() {
                *l = Some(v);
            }
        }
        Err(e) => {
            tracing::debug!(target: "update-checker", "Failed to check for new versions: {e:#}")
        }
    }
}

/// `tag_name` of the latest GitHub release, without a leading `v`.
async fn fetch_latest(http: &reqwest::Client, url: &str) -> anyhow::Result<String> {
    let body: Value = http
        .get(url)
        .header("accept", "application/vnd.github+json")
        .timeout(Duration::from_secs(30))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    let tag = body
        .get("tag_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .ok_or_else(|| anyhow::anyhow!("release has no tag_name"))?;
    Ok(tag.strip_prefix('v').unwrap_or(tag).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn reads_and_strips_tag_name() {
        let app = axum::Router::new()
            .route(
                "/ok",
                axum::routing::get(|| async {
                    axum::Json(serde_json::json!({"tag_name": "v1.2.3"}))
                }),
            )
            .route(
                "/none",
                axum::routing::get(|| async { axum::Json(serde_json::json!({})) }),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        tokio::spawn(async move { axum::serve(listener, app).await });
        let http = reqwest::Client::new();
        let v = fetch_latest(&http, &format!("http://{addr}/ok")).await;
        assert_eq!(v.expect("version"), "1.2.3");
        assert!(
            fetch_latest(&http, &format!("http://{addr}/none"))
                .await
                .is_err()
        );
        assert!(
            fetch_latest(&http, &format!("http://{addr}/missing"))
                .await
                .is_err()
        );
    }
}
