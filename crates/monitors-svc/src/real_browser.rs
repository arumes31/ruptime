//! Monitor type `real-browser`. Upstream: server/monitor-types/real-browser-monitor-type.js.
//! Uses CDP (chromiumoxide): a remote browser is a CDP endpoint, otherwise a local Chrome/Chromium is launched.
use std::time::{Duration, Instant};

use chromiumoxide::{Browser, BrowserConfig};
use futures::StreamExt;
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use serde_json::Value;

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

/// Upstream `isAllowedChromeExecutable` list (Windows list trimmed to the fixed install locations).
fn allowed_executables() -> Vec<String> {
    if cfg!(windows) {
        let env = |k: &str| std::env::var(k).unwrap_or_default();
        let mut v = Vec::new();
        for base in [
            env("LOCALAPPDATA"),
            env("PROGRAMFILES"),
            env("ProgramFiles(x86)"),
        ] {
            v.push(format!("{base}\\Google\\Chrome\\Application\\chrome.exe"));
            v.push(format!("{base}\\Chromium\\Application\\chrome.exe"));
        }
        v.push(format!(
            "{}\\Microsoft\\Edge\\Application\\msedge.exe",
            env("ProgramFiles(x86)")
        ));
        for drive in 'A'..='Z' {
            v.push(format!(
                "{drive}:\\Program Files\\Google\\Chrome\\Application\\chrome.exe"
            ));
            v.push(format!(
                "{drive}:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe"
            ));
        }
        v
    } else if cfg!(target_os = "macos") {
        vec![
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome".into(),
            "/Applications/Chromium.app/Contents/MacOS/Chromium".into(),
        ]
    } else {
        [
            "chromium",
            "chromium-browser",
            "google-chrome",
            "/usr/bin/chromium",
            "/usr/bin/chromium-browser",
            "/usr/bin/google-chrome",
            "/snap/bin/chromium",
        ]
        .map(String::from)
        .to_vec()
    }
}

/// Upstream `prepareChromeExecutable`: empty or `#playwright_chromium` = auto-detect; a user path must be
/// allow-listed unless RUPTIME_ALLOW_ALL_CHROME_EXEC=1.
fn chrome_executable(setting: Option<&str>) -> anyhow::Result<Option<String>> {
    match setting.map(str::trim) {
        None | Some("") => Ok(None),
        Some(s) if s.eq_ignore_ascii_case("#playwright_chromium") => Ok(None),
        Some(s) => {
            if std::env::var("RUPTIME_ALLOW_ALL_CHROME_EXEC").as_deref() == Ok("1")
                || allowed_executables().iter().any(|a| a == s)
            {
                Ok(Some(s.to_string()))
            } else {
                anyhow::bail!(
                    "This Chromium executable path is not allowed by default. If you are sure this is safe, please add an environment variable RUPTIME_ALLOW_ALL_CHROME_EXEC=1 to allow it."
                )
            }
        }
    }
}

/// Open a tab, navigate under `deadline`, and always close the tab (remote browsers are shared).
async fn visit(browser: &Browser, url: &str, deadline: Duration) -> anyhow::Result<i64> {
    let page = tokio::time::timeout(deadline, browser.new_page("about:blank"))
        .await
        .map_err(|_| anyhow::anyhow!("Navigation timeout of {deadline:?} exceeded"))??;
    let nav = tokio::time::timeout(deadline, async {
        page.goto(url).await?;
        Ok::<_, chromiumoxide::error::CdpError>(
            page.wait_for_navigation_response()
                .await?
                .and_then(|r| r.response.as_ref().map(|res| res.status)),
        )
    })
    .await;
    let _ = page.close().await;
    nav.map_err(|_| anyhow::anyhow!("Navigation timeout of {deadline:?} exceeded"))??
        .ok_or_else(|| anyhow::anyhow!("No response received"))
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
        &["url", "remote_browser"]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let url = ctx.monitor.url.clone().unwrap_or_default();
        validate_url(&url)?;
        // A fresh profile per local launch, so concurrent checks never share Chrome's process singleton.
        let profile = ctx.remote_browser.is_none().then(|| {
            std::env::temp_dir().join(format!("ruptime-chrome-{:016x}", rand::random::<u64>()))
        });
        let (mut browser, mut handler) = match (&ctx.remote_browser, &profile) {
            (Some(rb), _) => Browser::connect(rb.url.clone()).await?,
            // shortcut: Chrome is launched per check; upstream caches one browser.
            (None, profile) => {
                let mut builder = BrowserConfig::builder();
                if let Some(dir) = profile {
                    builder = builder.user_data_dir(dir);
                }
                if let Some(exe) =
                    chrome_executable(ctx.settings.get("chromeExecutable").and_then(Value::as_str))?
                {
                    builder = builder.chrome_executable(exe);
                }
                let config = builder.build().map_err(|_| {
                    anyhow::anyhow!("Chromium not found, please specify Chromium executable path in the settings page.")
                })?;
                match Browser::launch(config).await {
                    Ok(b) => b,
                    Err(e) => {
                        if let Some(dir) = profile {
                            let _ = tokio::fs::remove_dir_all(dir).await;
                        }
                        return Err(e.into());
                    }
                }
            }
        };
        let events = tokio::spawn(async move { while handler.next().await.is_some() {} });
        let start = Instant::now();
        let res = visit(&browser, &url, interval_deadline(&ctx.monitor)).await;
        if let Some(dir) = &profile {
            let _ = browser.close().await;
            let _ = browser.wait().await;
            let _ = tokio::fs::remove_dir_all(dir).await;
        }
        events.abort();
        let status = res?;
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

    #[test]
    fn chrome_executable_allow_list() {
        assert_eq!(chrome_executable(None).unwrap(), None);
        assert_eq!(
            chrome_executable(Some("#playwright_chromium")).unwrap(),
            None
        );
        let allowed = allowed_executables().remove(0);
        assert_eq!(chrome_executable(Some(&allowed)).unwrap(), Some(allowed));
        assert!(
            chrome_executable(Some("/tmp/evil"))
                .unwrap_err()
                .to_string()
                .contains("not allowed by default")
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
            monitor: ruptime_plugin::ruptime_core::Monitor {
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
            child_names: vec![],
            settings: Default::default(),
            state: None,
            last_heartbeat: None,
            now: chrono::Utc::now(),
        };
        let r = RealBrowser.check(&ctx).await.unwrap();
        assert_eq!(r.msg, "200");
    }
}
