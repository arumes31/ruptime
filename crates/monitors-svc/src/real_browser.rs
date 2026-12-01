//! Monitor type `real-browser`. Upstream: server/monitor-types/real-browser-monitor-type.js.
//! Uses CDP (chromiumoxide): a remote browser is a CDP endpoint, otherwise a local Chrome/Chromium is launched.
use std::time::Instant;

use chromiumoxide::{Browser, BrowserConfig};
use futures::StreamExt;
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::{CheckContext, CheckResult, MonitorType};

use crate::util::{elapsed_ms, interval_deadline};

pub struct RealBrowser;

/// Prevent local file inclusion (GHSA-2qgm-m29m-cj2h): only http(s) URLs.
fn validate_url(url: &str) -> anyhow::Result<()> {
    let u = url::Url::parse(url)?;
    if u.scheme() != "http" && u.scheme() != "https" {
        anyhow::bail!("Invalid url protocol, only http and https are allowed.");
    }
    Ok(())
}

async fn visit(browser: &mut Browser, url: &str) -> anyhow::Result<i64> {
    let page = browser.new_page("about:blank").await?;
    let start = page.goto(url).await;
    let status = match start {
        Ok(p) => p.wait_for_navigation_response().await?.and_then(|r| r.response.as_ref().map(|res| res.status)),
        Err(e) => {
            let _ = page.close().await;
            return Err(e.into());
        }
    };
    let _ = page.close().await;
    status.ok_or_else(|| anyhow::anyhow!("No response received"))
}

#[async_trait]
impl MonitorType for RealBrowser {
    fn id(&self) -> &'static str {
        "real-browser"
    }
    fn name(&self) -> &'static str {
        "HTTP(s) - Browser Engine (Chrome/Chromium)"
    }
    fn common(&self) -> &'static [&'static str] {
        &["url"]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let url = ctx.monitor.url.clone().unwrap_or_default();
        validate_url(&url)?;
        let (mut browser, mut handler) = match &ctx.remote_browser {
            Some(rb) => Browser::connect(rb.url.clone()).await?,
            // shortcut: Chrome is auto-detected and launched per check; upstream caches one browser and
            // reads the `chromeExecutable` setting, which `CheckContext` does not carry.
            None => {
                let config = BrowserConfig::builder().build().map_err(|_| {
                    anyhow::anyhow!("Chromium not found, please specify Chromium executable path in the settings page.")
                })?;
                Browser::launch(config).await?
            }
        };
        let events = tokio::spawn(async move { while handler.next().await.is_some() {} });
        let start = Instant::now();
        let res = tokio::time::timeout(interval_deadline(&ctx.monitor), visit(&mut browser, &url)).await;
        if ctx.remote_browser.is_none() {
            let _ = browser.close().await;
            let _ = browser.wait().await;
        }
        events.abort();
        let status = res.map_err(|_| anyhow::anyhow!("Navigation timeout of {:?} exceeded", interval_deadline(&ctx.monitor)))??;
        if (200..400).contains(&status) {
            Ok(CheckResult::up(status.to_string(), Some(elapsed_ms(start))))
        } else {
            anyhow::bail!("{status}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_http_urls() {
        assert!(validate_url("https://example.com").is_ok());
        assert_eq!(
            validate_url("file:///etc/passwd").unwrap_err().to_string(),
            "Invalid url protocol, only http and https are allowed."
        );
    }

    #[tokio::test]
    #[ignore = "needs a local Chrome/Chromium"]
    async fn local_chrome_reports_status() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello").await;
            }
        });
        let ctx = CheckContext {
            monitor: kuma_plugin::kuma_core::Monitor {
                kind: "real-browser".into(),
                url: Some(format!("http://{addr}/")),
                interval: 30,
                ..Default::default()
            },
            http: reqwest::Client::new(),
            proxy: None,
            docker_host: None,
            remote_browser: None,
            children: vec![],
            last_heartbeat: None,
            now: chrono::Utc::now(),
        };
        let r = RealBrowser.check(&ctx).await.unwrap();
        assert_eq!(r.msg, "200");
    }
}
