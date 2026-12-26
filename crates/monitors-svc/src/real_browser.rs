//! Monitor type `real-browser`. Upstream: server/monitor-types/real-browser-monitor-type.js.
//! Uses CDP (chromiumoxide): a remote browser is a Chrome DevTools endpoint (upstream connects to a
//! Playwright server instead, which has no Rust client), otherwise a local Chrome/Chromium is launched.
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use chromiumoxide::browser::BrowserConfigBuilder;
use chromiumoxide::cdp::browser_protocol::page::CaptureScreenshotFormat;
use chromiumoxide::cdp::browser_protocol::target::{
    CreateBrowserContextParams, CreateTargetParams,
};
use chromiumoxide::detection::default_executable;
use chromiumoxide::page::ScreenshotParams;
use chromiumoxide::{Browser, BrowserConfig};
use futures::StreamExt;
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{Field, Monitor};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use serde_json::Value;

#[cfg(target_os = "linux")]
use crate::confine;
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

const NOT_CDP: &str = "If it is a Playwright server: this endpoint speaks the Playwright protocol; ruptime needs a Chrome DevTools (CDP) endpoint, e.g. browserless ws://host:3000 or chrome --remote-debugging-port";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);

/// `webSocketDebuggerUrl` of `<base>/json/version`, pointed back at the host, port and TLS of `base`
/// (Chrome answers with the address it listens on, which is wrong behind a port mapping or proxy).
fn debugger_url(base: &url::Url, version_json: &Value) -> Option<String> {
    let mut ws = url::Url::parse(version_json.get("webSocketDebuggerUrl")?.as_str()?).ok()?;
    let tls = matches!(base.scheme(), "https" | "wss");
    ws.set_scheme(if tls { "wss" } else { "ws" }).ok()?;
    ws.set_host(base.host_str()).ok()?;
    ws.set_port(base.port()).ok()?;
    if ws.query().is_none() {
        // e.g. browserless `?token=...`
        ws.set_query(base.query());
    }
    Some(ws.into())
}

/// The CDP WebSocket URL of a remote browser setting: `ws(s)://host/devtools/browser/<id>` is used
/// as is; `http(s)://host:port` and a bare `ws(s)://host:port` are resolved through `/json/version`.
async fn cdp_url(setting: &str) -> anyhow::Result<String> {
    let base = url::Url::parse(setting.trim())
        .map_err(|e| anyhow::anyhow!("Invalid remote browser URL: {e}"))?;
    let http = match base.scheme() {
        "http" | "https" => true,
        "ws" | "wss" => false,
        other => anyhow::bail!(
            "Invalid remote browser URL protocol \"{other}\", use ws://, wss://, http:// or https://"
        ),
    };
    if !http && !base.path().trim_matches('/').is_empty() {
        return Ok(base.into());
    }
    let mut version = base.clone();
    let scheme = if matches!(base.scheme(), "https" | "wss") {
        "https"
    } else {
        "http"
    };
    version
        .set_scheme(scheme)
        .map_err(|()| anyhow::anyhow!("Invalid remote browser URL"))?;
    version.set_path("/json/version");
    let found = async {
        let res = reqwest::Client::builder()
            .timeout(CONNECT_TIMEOUT)
            .build()?
            .get(version)
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("{:#}", anyhow::Error::from(e.without_url())))?;
        let status = res.status();
        let body = res.json::<Value>().await.ok();
        body.as_ref()
            .and_then(|b| debugger_url(&base, b))
            .ok_or_else(|| {
                anyhow::anyhow!("/json/version answered {status} without webSocketDebuggerUrl")
            })
    }
    .await;
    match found {
        Ok(ws) => Ok(ws),
        // A bare ws:// URL may still be a CDP endpoint that has no /json/version.
        Err(_) if !http => Ok(base.into()),
        Err(e) => anyhow::bail!("No Chrome DevTools endpoint at this address ({e}). {NOT_CDP}"),
    }
}

/// A browser with its event pump; `profile` is the temporary profile of a locally launched one.
struct Session {
    browser: Browser,
    events: tokio::task::JoinHandle<()>,
    profile: Option<std::path::PathBuf>,
    /// `Browser.getVersion` product, e.g. "HeadlessChrome/131.0.6778.85".
    product: String,
}

impl Session {
    async fn open(
        browser: Browser,
        mut handler: chromiumoxide::Handler,
        profile: Option<std::path::PathBuf>,
    ) -> anyhow::Result<Self> {
        let events = tokio::spawn(async move { while handler.next().await.is_some() {} });
        let mut session = Session {
            browser,
            events,
            profile,
            product: String::new(),
        };
        // The first CDP command: anything that is not a DevTools endpoint fails or stays silent here.
        match tokio::time::timeout(CONNECT_TIMEOUT, session.browser.version()).await {
            Ok(Ok(v)) => {
                session.product = v.product;
                Ok(session)
            }
            other => {
                session.close().await;
                let reason = match other {
                    Ok(Err(e)) => e.to_string(),
                    _ => "no answer".into(),
                };
                anyhow::bail!("No Chrome DevTools Protocol answer from the browser ({reason})")
            }
        }
    }

    /// Connect to a remote browser over CDP.
    async fn remote(setting: &str) -> anyhow::Result<Self> {
        let ws = cdp_url(setting).await?;
        let (browser, handler) = tokio::time::timeout(CONNECT_TIMEOUT, Browser::connect(ws))
            .await
            .map_err(|_| anyhow::anyhow!("Connection to remote browser timed out."))?
            .map_err(|e| anyhow::anyhow!("Cannot connect to the remote browser over the Chrome DevTools Protocol ({e}). {NOT_CDP}"))?;
        Self::open(browser, handler, None)
            .await
            .map_err(|e| anyhow::anyhow!("{e}. {NOT_CDP}"))
    }

    /// Launch a local Chrome/Chromium with a fresh profile, so concurrent checks never share
    /// Chrome's process singleton.
    // shortcut: Chrome is launched per check; upstream caches one browser.
    async fn local(executable: Option<&str>) -> anyhow::Result<Self> {
        let profile =
            std::env::temp_dir().join(format!("ruptime-chrome-{:016x}", rand::random::<u64>()));
        let exe = match chrome_executable(executable)? {
            Some(exe) => exe.into(),
            None => default_executable(Default::default()).map_err(|_| {
                anyhow::anyhow!(
                    "Chromium not found, please specify Chromium executable path in the settings page."
                )
            })?,
        };
        let mut builder = BrowserConfig::builder().user_data_dir(&profile);
        // Docker's default seccomp profile blocks Chrome's sandbox: `confine` takes its place there.
        if std::env::var_os("RUPTIME_CONTAINER").is_some() {
            // Docker's 64 MB /dev/shm crashes Chromium on heavy pages; use /tmp instead
            builder = builder.no_sandbox().arg("--disable-dev-shm-usage");
            builder = confined(builder, exe, &profile).await?;
        } else {
            builder = builder.chrome_executable(exe);
        }
        match Browser::launch(builder.build().map_err(anyhow::Error::msg)?).await {
            Ok((browser, handler)) => Self::open(browser, handler, Some(profile)).await,
            Err(e) => {
                let _ = tokio::fs::remove_dir_all(&profile).await;
                Err(e.into())
            }
        }
    }

    /// Browser version as upstream reports it, e.g. "131.0.6778.85".
    fn version(&self) -> String {
        self.product
            .split_once('/')
            .map_or(self.product.as_str(), |(_, v)| v)
            .to_string()
    }

    /// Stop a launched browser and remove its profile; a remote browser is only disconnected.
    async fn close(mut self) {
        if let Some(dir) = &self.profile {
            let _ = self.browser.close().await;
            let _ = self.browser.wait().await;
            let _ = tokio::fs::remove_dir_all(dir).await;
        }
        self.events.abort();
    }
}

/// The browser locked into its `profile` directory (see `confine`), or as it is on a kernel without Landlock.
#[cfg(target_os = "linux")]
async fn confined(
    builder: BrowserConfigBuilder,
    exe: PathBuf,
    profile: &Path,
) -> anyhow::Result<BrowserConfigBuilder> {
    static SUPPORTED: std::sync::LazyLock<bool> = std::sync::LazyLock::new(|| {
        let ok = confine::supported();
        if !ok {
            tracing::warn!(
                "This kernel has no Landlock: Chromium runs unconfined. Use a remote browser if monitors open untrusted pages."
            );
        }
        ok
    });
    if !*SUPPORTED {
        return Ok(builder.chrome_executable(exe));
    }
    // The directory has to exist before the browser is locked into it.
    tokio::fs::create_dir(profile).await?;
    Ok(builder
        .chrome_executable(std::env::current_exe()?)
        .env(confine::EXE, exe.to_string_lossy())
        .env(confine::DIR, profile.to_string_lossy()))
}

#[cfg(not(target_os = "linux"))]
async fn confined(
    builder: BrowserConfigBuilder,
    exe: PathBuf,
    _profile: &Path,
) -> anyhow::Result<BrowserConfigBuilder> {
    Ok(builder.chrome_executable(exe))
}

/// Upstream `testRemoteBrowser`: connect over CDP and return the browser version.
pub async fn test_remote(url: &str) -> anyhow::Result<String> {
    let session = Session::remote(url).await?;
    let version = session.version();
    session.close().await;
    Ok(version)
}

/// Upstream `testChrome`: launch the executable (empty = auto-detect; a path must be on the
/// allow-list unless RUPTIME_ALLOW_ALL_CHROME_EXEC=1) and return its version.
pub async fn test_chrome(executable: &str) -> anyhow::Result<String> {
    let session = Session::local(Some(executable)).await?;
    let version = session.version();
    session.close().await;
    Ok(version)
}

/// What one visit needs besides the browser.
struct Visit<'a> {
    url: &'a str,
    /// Navigation deadline (upstream `interval * 0.8`).
    deadline: Duration,
    screenshot_delay: Duration,
    screenshot: std::path::PathBuf,
}

/// Navigate in an isolated browser context (upstream `browser.newContext()`), save the screenshot,
/// and always dispose the context with its tab (remote browsers are shared).
/// Returns the HTTP status and the navigation time in ms.
async fn visit(browser: &Browser, v: &Visit<'_>) -> anyhow::Result<(i64, f64)> {
    let timed_out = || anyhow::anyhow!("Navigation timeout of {:?} exceeded", v.deadline);
    let context = tokio::time::timeout(
        v.deadline,
        browser.create_browser_context(CreateBrowserContextParams::default()),
    )
    .await
    .map_err(|_| timed_out())??;
    let run = async {
        let target = CreateTargetParams::builder()
            .url("about:blank")
            .browser_context_id(context.clone())
            .build()
            .map_err(|e| anyhow::anyhow!(e))?;
        let start = Instant::now();
        let status = tokio::time::timeout(v.deadline, async {
            let page = browser.new_page(target).await?;
            page.goto(v.url).await?;
            let status = page
                .wait_for_navigation_response()
                .await?
                .and_then(|r| r.response.as_ref().map(|res| res.status));
            Ok::<_, chromiumoxide::error::CdpError>((page, status))
        })
        .await
        .map_err(|_| timed_out())??;
        let (page, status) = status;
        let ping = elapsed_ms(start);
        if !v.screenshot_delay.is_zero() {
            tokio::time::sleep(v.screenshot_delay).await;
        }
        let png = tokio::time::timeout(
            v.deadline,
            page.screenshot(
                ScreenshotParams::builder()
                    .format(CaptureScreenshotFormat::Png)
                    .build(),
            ),
        )
        .await
        .map_err(|_| anyhow::anyhow!("Screenshot timeout of {:?} exceeded", v.deadline))??;
        if let Some(dir) = v.screenshot.parent() {
            tokio::fs::create_dir_all(dir).await?;
        }
        tokio::fs::write(&v.screenshot, png).await?;
        let status = status.ok_or_else(|| anyhow::anyhow!("No response received"))?;
        Ok((status, ping))
    }
    .await;
    let _ = tokio::time::timeout(CONNECT_TIMEOUT, browser.dispose_browser_context(context)).await;
    run
}

/// `screenshot_delay` in ms; upstream's save-time rules (also enforced by [`crate::validate`]).
pub(crate) fn screenshot_delay(m: &Monitor) -> anyhow::Result<Duration> {
    let delay = match m.config.get("screenshot_delay") {
        None | Some(Value::Null) => return Ok(Duration::ZERO),
        Some(Value::String(s)) if s.trim().is_empty() => return Ok(Duration::ZERO),
        Some(Value::String(s)) => s.trim().parse::<f64>().unwrap_or(f64::NAN),
        Some(v) => v.as_f64().unwrap_or(f64::NAN),
    };
    if delay.is_nan() || delay < 0.0 {
        anyhow::bail!("Screenshot delay must be a non-negative number");
    }
    let interval_ms = f64::from(m.interval) * 1000.0;
    for (factor, text) in [(0.8, "0.8"), (0.5, "0.5")] {
        let max = interval_ms * factor;
        if delay >= max {
            anyhow::bail!("Screenshot delay must be less than {max}ms ({text} \u{d7} interval)");
        }
    }
    Ok(Duration::from_secs_f64(delay / 1000.0))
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
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::number("screenshot_delay", "Screenshot Delay (ms)")
                .default_value(0)
                .help("Optionally wait this many milliseconds before taking the screenshot. Maximum: 0.5 \u{d7} interval. Higher values keep the browser open longer, which may increase memory usage with many concurrent monitors."),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let m = &ctx.monitor;
        let url = m.url.clone().unwrap_or_default();
        validate_url(&url)?;
        let v = Visit {
            url: &url,
            deadline: interval_deadline(m),
            screenshot_delay: screenshot_delay(m)?,
            screenshot: std::path::Path::new(&ctx.data_dir)
                .join("screenshots")
                .join(format!("{}.png", m.id)),
        };
        let session = match &ctx.remote_browser {
            Some(rb) => Session::remote(&rb.url).await?,
            None => {
                Session::local(ctx.settings.get("chromeExecutable").and_then(Value::as_str)).await?
            }
        };
        let res = visit(&session.browser, &v).await;
        session.close().await;
        let (status, ping) = res?;
        // Upstream's fixed rule; accepted status codes do not apply to this type.
        if (200..400).contains(&status) {
            Ok(CheckResult::up(status.to_string(), Some(ping)))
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

    #[test]
    fn debugger_url_points_back_at_the_configured_host() {
        let v =
            serde_json::json!({"webSocketDebuggerUrl": "ws://127.0.0.1:9222/devtools/browser/abc"});
        let url = |base: &str| debugger_url(&url::Url::parse(base).unwrap(), &v);
        assert_eq!(
            url("http://chrome.lan:19222").as_deref(),
            Some("ws://chrome.lan:19222/devtools/browser/abc")
        );
        assert_eq!(
            url("https://chrome.example/?token=t").as_deref(),
            Some("wss://chrome.example/devtools/browser/abc?token=t")
        );
        assert_eq!(
            debugger_url(
                &url::Url::parse("http://h").unwrap(),
                &serde_json::json!({})
            ),
            None
        );
    }

    #[tokio::test]
    async fn full_devtools_urls_are_used_as_is() {
        assert_eq!(
            cdp_url("ws://h:9222/devtools/browser/abc").await.unwrap(),
            "ws://h:9222/devtools/browser/abc"
        );
        assert!(
            cdp_url("ftp://h")
                .await
                .unwrap_err()
                .to_string()
                .contains("Invalid remote browser URL protocol")
        );
    }

    /// A server that answers every HTTP request with 404 (no `/json/version`).
    async fn not_found_server() -> std::net::SocketAddr {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let _ = s
                    .write_all(
                        b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    )
                    .await;
            }
        });
        addr
    }

    #[tokio::test]
    async fn http_endpoint_without_devtools_is_rejected() {
        let addr = not_found_server().await;
        let e = test_remote(&format!("http://{addr}"))
            .await
            .unwrap_err()
            .to_string();
        assert!(
            e.starts_with("No Chrome DevTools endpoint at this address"),
            "{e}"
        );
        assert!(e.contains("Playwright protocol"), "{e}");
    }

    #[tokio::test]
    async fn websocket_server_that_is_not_cdp_fails_the_test() {
        // Like a Playwright server: the WebSocket handshake succeeds, CDP commands get no CDP answer.
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = l.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                tokio::spawn(async move {
                    // The bare-URL probe of /json/version is not a WebSocket handshake and fails here.
                    let Ok(mut ws) = tokio_tungstenite::accept_async(s).await else {
                        return;
                    };
                    let _ = ws.next().await;
                    let _ = ws.close(None).await;
                });
            }
        });
        let e = test_remote(&format!("ws://{addr}"))
            .await
            .unwrap_err()
            .to_string();
        assert!(e.contains("Chrome DevTools"), "{e}");
        assert!(e.contains("Playwright protocol"), "{e}");
    }

    /// Fails when `async-tungstenite` in Cargo.toml is not the version chromiumoxide uses.
    #[tokio::test]
    async fn wss_remote_browser_starts_a_tls_handshake() {
        use tokio::io::AsyncReadExt;
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("wss://{}/devtools/browser/x", l.local_addr().unwrap());
        let first_byte =
            tokio::spawn(async move { l.accept().await.unwrap().0.read_u8().await.ok() });
        let e = test_remote(&url).await.unwrap_err().to_string();
        assert_eq!(first_byte.await.unwrap(), Some(0x16), "no ClientHello: {e}");
    }

    #[tokio::test]
    async fn test_chrome_refuses_paths_off_the_allow_list() {
        assert!(
            test_chrome("/tmp/evil")
                .await
                .unwrap_err()
                .to_string()
                .contains("not allowed by default")
        );
    }

    /// Check a tiny page served on `bind` (reached by the browser as `page_host`) and expect the
    /// status 200 and a PNG screenshot of monitor 7.
    async fn check_page(bind: &str, page_host: &str, remote: Option<&str>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind(bind).await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let mut buf = [0u8; 4096];
                let _ = s.read(&mut buf).await;
                let _ = s.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello").await;
            }
        });
        let data_dir =
            std::env::temp_dir().join(format!("ruptime-shot-{:08x}", rand::random::<u32>()));
        let ctx = CheckContext {
            monitor: ruptime_plugin::ruptime_core::Monitor {
                id: 7,
                kind: "real-browser".into(),
                url: Some(format!("http://{page_host}:{port}/")),
                interval: 30,
                config: serde_json::json!({"screenshot_delay": 200})
                    .as_object()
                    .cloned()
                    .unwrap(),
                ..Default::default()
            },
            http: reqwest::Client::new(),
            proxy: None,
            docker_host: None,
            remote_browser: remote.map(|url| ruptime_plugin::ruptime_core::RemoteBrowser {
                id: 1,
                name: "remote".into(),
                url: url.into(),
            }),
            children: vec![],
            child_names: vec![],
            children_paused: 0,
            data_dir: data_dir.to_string_lossy().into_owned(),
            settings: Default::default(),
            state: None,
            last_heartbeat: None,
            now: chrono::Utc::now(),
        };
        let r = RealBrowser.check(&ctx).await.unwrap();
        assert_eq!(r.msg, "200");
        let png = std::fs::read(data_dir.join("screenshots").join("7.png")).unwrap();
        assert!(png.starts_with(b"\x89PNG"));
        let _ = std::fs::remove_dir_all(&data_dir);
    }

    #[tokio::test]
    #[ignore = "needs a local Chrome/Chromium"]
    async fn local_chrome_reports_status() {
        check_page("127.0.0.1:0", "127.0.0.1", None).await;
        let version = test_chrome("").await.unwrap();
        assert!(
            version.starts_with(|c: char| c.is_ascii_digit()),
            "{version}"
        );
    }

    #[tokio::test]
    #[ignore = "needs docker run -d --name ruptime-test-chrome -p 59222:9222 chromedp/headless-shell"]
    async fn remote_cdp_browser() {
        let remote = "http://127.0.0.1:59222";
        let version = test_remote(remote).await.unwrap();
        assert!(
            version.starts_with(|c: char| c.is_ascii_digit()),
            "{version}"
        );
        check_page("0.0.0.0:0", "host.docker.internal", Some(remote)).await;
    }
}
