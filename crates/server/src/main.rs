//! ruptime server binary. OWNER: orchestrator.
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::any;
use ruptime_core::ApiError;
use ruptime_plugin::{MonitorRegistry, NotifierRegistry};
use ruptime_state::{AppState, Config};
use tokio::sync::{broadcast, mpsc};
use tower::ServiceExt;
use tower_http::services::ServeDir;

const USAGE: &str = "\
Usage:
  ruptime                                              start the server
  ruptime reset-password [--username U] --new-password P
  ruptime remove-2fa [--username U]
  ruptime import-upstream <path-to-kuma.db | mysql://user:pass@host/db> [--auth-secret S]
      (S decrypts 2FA secrets; default env UPTIME_KUMA_AUTH_SECRET, then authSecret in db-config.json)
  ruptime --help | --version

Environment: DATABASE_URL (required), RUPTIME_HOST / HOST, RUPTIME_PORT / PORT, RUPTIME_SSL_KEY and
RUPTIME_SSL_CERT (PEM files, switch to HTTPS), RUPTIME_DISABLE_FRAME_SAMEORIGIN=1,
RUPTIME_CLOUDFLARED_TOKEN / UPTIME_KUMA_CLOUDFLARED_TOKEN (start a Cloudflare tunnel). A .env file in the
working directory is loaded; variables already set win.";

enum Cmd {
    Serve,
    Help,
    Version,
    ResetPassword {
        username: Option<String>,
        password: String,
    },
    Remove2fa {
        username: Option<String>,
    },
    ImportUpstream {
        source: String,
        auth_secret: Option<String>,
    },
}

fn parse_args(args: &[String]) -> anyhow::Result<Cmd> {
    let Some((first, rest)) = args.split_first() else {
        return Ok(Cmd::Serve);
    };
    if first == "import-upstream" {
        return match rest {
            [source] if !source.starts_with("--") => Ok(Cmd::ImportUpstream {
                source: source.clone(),
                auth_secret: None,
            }),
            [source, flag, secret] | [flag, secret, source]
                if flag == "--auth-secret" && !source.starts_with("--") =>
            {
                Ok(Cmd::ImportUpstream {
                    source: source.clone(),
                    auth_secret: Some(secret.clone()),
                })
            }
            _ => anyhow::bail!(
                "import-upstream needs one source

{USAGE}"
            ),
        };
    }
    let mut username = None;
    let mut password = None;
    let mut it = rest.iter();
    while let Some(a) = it.next() {
        let mut value = |name: &str| {
            it.next()
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("{name} needs a value"))
        };
        match a.as_str() {
            "--username" => username = Some(value("--username")?),
            "--new-password" => password = Some(value("--new-password")?),
            other => anyhow::bail!("unknown argument {other:?}\n\n{USAGE}"),
        }
    }
    Ok(match first.as_str() {
        "--help" | "-h" | "help" => Cmd::Help,
        "--version" | "-V" | "version" => Cmd::Version,
        "reset-password" => Cmd::ResetPassword {
            username,
            password: password
                .ok_or_else(|| anyhow::anyhow!("--new-password is required\n\n{USAGE}"))?,
        },
        "remove-2fa" if password.is_none() => Cmd::Remove2fa { username },
        other => anyhow::bail!("unknown command {other:?}\n\n{USAGE}"),
    })
}

/// `KEY=VALUE` lines of a .env file: `#` comments, optional `export `, optional matching quotes.
fn parse_dotenv(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            let line = line.strip_prefix("export ").unwrap_or(line);
            if line.is_empty() || line.starts_with('#') {
                return None;
            }
            let (k, v) = line.split_once('=')?;
            let k = k.trim();
            if k.is_empty() || !k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return None;
            }
            let v = v.trim();
            let v = [('"', '"'), ('\'', '\'')]
                .iter()
                .find_map(|(a, b)| v.strip_prefix(*a)?.strip_suffix(*b))
                .unwrap_or(v);
            Some((k.to_string(), v.to_string()))
        })
        .collect()
}

/// Loads `./.env` without overriding variables that are already set. Must run before any thread exists.
fn load_dotenv() {
    let Ok(text) = std::fs::read_to_string(".env") else {
        return;
    };
    for (k, v) in parse_dotenv(&text) {
        if std::env::var_os(&k).is_none() {
            // SAFETY: called first thing in `main`, before the tokio runtime or any other thread starts,
            // so no other thread can read the environment concurrently.
            unsafe { std::env::set_var(k, v) };
        }
    }
}

fn main() -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    ruptime_monitors_svc::confine::run_if_requested()?;
    load_dotenv();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cmd = parse_args(&args)?;
    match cmd {
        Cmd::Help => {
            println!("{USAGE}");
            return Ok(());
        }
        Cmd::Version => {
            println!("ruptime {}", env!("CARGO_PKG_VERSION"));
            return Ok(());
        }
        _ => {}
    }
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?
        .block_on(run(cmd))
}

async fn run(cmd: Cmd) -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    // Both ring and aws-lc-rs are linked; pick one process-wide so rustls never has to guess.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let mut config = Config::from_env()?;
    // Unprefixed HOST / PORT as fallbacks (upstream reads both).
    if std::env::var_os("RUPTIME_HOST").is_none()
        && let Ok(h) = std::env::var("HOST")
        && !h.is_empty()
    {
        config.host = h;
    }
    if std::env::var_os("RUPTIME_PORT").is_none()
        && let Ok(p) = std::env::var("PORT")
        && !p.is_empty()
    {
        config.port = p.parse()?;
    }
    let db = ruptime_state::connect(&config.database_url).await?;

    match cmd {
        Cmd::ResetPassword { username, password } => {
            let name = ruptime_auth::reset_password(&db, username.as_deref(), &password).await?;
            println!("Password reset for user {name:?}.");
            return Ok(());
        }
        Cmd::Remove2fa { username } => {
            let name = ruptime_auth::remove_2fa(&db, username.as_deref()).await?;
            println!("2FA removed for user {name:?}.");
            return Ok(());
        }
        Cmd::ImportUpstream {
            source,
            auth_secret,
        } => {
            // Upstream's own precedence: env UPTIME_KUMA_AUTH_SECRET before db-config.json (read by the importer).
            let opts = ruptime_import::ImportOptions {
                auth_secret: auth_secret.or_else(|| std::env::var("UPTIME_KUMA_AUTH_SECRET").ok()),
            };
            let report = ruptime_import::import_upstream(&db, &source, &opts).await?;
            println!("{report}");
            return Ok(());
        }
        Cmd::Serve | Cmd::Help | Cmd::Version => {}
    }
    ruptime_auth::ensure_initial_admin(&db).await?;

    let monitors = MonitorRegistry::from_types(
        ruptime_monitors_net::all()
            .into_iter()
            .chain(ruptime_monitors_svc::all()),
    );
    let notifiers = NotifierRegistry::from_providers(
        ruptime_notify_a::all()
            .into_iter()
            .chain(ruptime_notify_b::all()),
    );
    let (events, _) = broadcast::channel(1024);
    let (engine_tx, engine_rx) = mpsc::unbounded_channel();
    let http = reqwest::Client::builder()
        .user_agent(concat!("ruptime/", env!("CARGO_PKG_VERSION")))
        .build()?;

    let state = AppState {
        db,
        config: Arc::new(config.clone()),
        monitors: Arc::new(monitors),
        notifiers: Arc::new(notifiers),
        events,
        engine: engine_tx,
        http,
    };
    tokio::spawn(ruptime_engine::run(state.clone(), engine_rx));
    tokio::spawn(ruptime_auth::update_check::run(
        state.db.clone(),
        state.http.clone(),
    ));
    let cloudflared_token = ["RUPTIME_CLOUDFLARED_TOKEN", "UPTIME_KUMA_CLOUDFLARED_TOKEN"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.trim().is_empty()));
    let db = state.db.clone();

    let frame_sameorigin = std::env::var("RUPTIME_DISABLE_FRAME_SAMEORIGIN").as_deref() != Ok("1");
    let app = app(state, frame_sameorigin);

    let addr: SocketAddr = tokio::net::lookup_host((config.host.as_str(), config.port))
        .await?
        .next()
        .ok_or_else(|| anyhow::anyhow!("cannot resolve {}", config.host))?;
    let tls = match (
        std::env::var("RUPTIME_SSL_KEY")
            .ok()
            .filter(|v| !v.is_empty()),
        std::env::var("RUPTIME_SSL_CERT")
            .ok()
            .filter(|v| !v.is_empty()),
    ) {
        (Some(key), Some(cert)) => {
            Some(axum_server::tls_rustls::RustlsConfig::from_pem_file(cert, key).await?)
        }
        _ => None,
    };
    // Upstream starts the tunnel at the end of startup; a failure is logged, not fatal.
    if let Err(e) = ruptime_api::cloudflared::autostart(&db, cloudflared_token).await {
        tracing::error!("cloudflared autostart failed: {e:#}");
    }
    let handle = axum_server::Handle::new();
    let served = serve(app, addr, tls, handle, shutdown_signal()).await;
    ruptime_engine::drain(Duration::from_secs(20)).await;
    ruptime_api::cloudflared::shutdown().await;
    served
}

/// Serves until `shutdown` resolves, then drains connections for up to 10 s.
async fn serve(
    app: axum::Router,
    addr: SocketAddr,
    tls: Option<axum_server::tls_rustls::RustlsConfig>,
    handle: axum_server::Handle<SocketAddr>,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> anyhow::Result<()> {
    tokio::spawn({
        let handle = handle.clone();
        async move {
            shutdown.await;
            tracing::info!("shutting down");
            handle.graceful_shutdown(Some(Duration::from_secs(10)));
        }
    });
    let service = app.into_make_service_with_connect_info::<SocketAddr>();
    match tls {
        Some(tls) => {
            tracing::info!("listening on https://{addr}");
            axum_server::bind_rustls(addr, tls)
                .handle(handle)
                .serve(service)
                .await?;
        }
        None => {
            tracing::info!("listening on http://{addr}");
            axum_server::bind(addr)
                .handle(handle)
                .serve(service)
                .await?;
        }
    }
    Ok(())
}

fn app(state: AppState, frame_sameorigin: bool) -> axum::Router {
    let mut app = axum::Router::new()
        .merge(ruptime_auth::router())
        .merge(ruptime_api::router())
        .merge(ruptime_public::router())
        // Unknown API paths answer like the API does, not with the SPA.
        .route("/api/{*rest}", any(api_not_found))
        .fallback(static_or_spa)
        .with_state(state)
        .layer(tower_http::compression::CompressionLayer::new())
        .layer(axum::middleware::map_response(security_headers))
        .layer(tower_http::trace::TraceLayer::new_for_http());
    if frame_sameorigin {
        app = app.layer(axum::middleware::map_response(frame_options));
    }
    app
}

/// Headers every response gets unless a handler set its own. No script-src: status pages may load the
/// configured analytics script, and HSTS belongs to whatever terminates HTTPS.
async fn security_headers(mut res: Response) -> Response {
    let h = res.headers_mut();
    h.entry(header::X_CONTENT_TYPE_OPTIONS)
        .or_insert(HeaderValue::from_static("nosniff"));
    h.entry(header::REFERRER_POLICY)
        .or_insert(HeaderValue::from_static("strict-origin-when-cross-origin"));
    h.entry(header::CONTENT_SECURITY_POLICY)
        .or_insert(HeaderValue::from_static(
            "object-src 'none'; base-uri 'self'",
        ));
    res
}

async fn frame_options(mut res: Response) -> Response {
    res.headers_mut()
        .entry(header::X_FRAME_OPTIONS)
        .or_insert(HeaderValue::from_static("SAMEORIGIN"));
    res
}

async fn api_not_found() -> Response {
    (
        StatusCode::NOT_FOUND,
        axum::Json(ApiError {
            error: "Not found".into(),
        }),
    )
        .into_response()
}

/// Static files from the web dir, else the SPA's index.html (the client router handles the path).
async fn static_or_spa(State(state): State<AppState>, req: Request) -> Response {
    let files = ServeDir::new(&state.config.web_dir);
    match files.oneshot(req).await {
        Ok(res) if res.status() != StatusCode::NOT_FOUND => res.into_response(),
        Ok(_) => ruptime_public::spa_index(State(state)).await,
        Err(never) => match never {},
    }
}

async fn shutdown_signal() {
    let ctrl_c = async {
        if let Err(e) = tokio::signal::ctrl_c().await {
            tracing::warn!("cannot listen for Ctrl+C: {e}");
            std::future::pending::<()>().await;
        }
    };
    #[cfg(unix)]
    let term = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut s) => {
                s.recv().await;
            }
            Err(e) => {
                tracing::warn!("cannot listen for SIGTERM: {e}");
                std::future::pending::<()>().await;
            }
        }
    };
    #[cfg(not(unix))]
    let term = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {}
        () = term => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webhooks_leave_out_every_password_field() {
        let types = ruptime_monitors_net::all()
            .into_iter()
            .chain(ruptime_monitors_svc::all());
        for f in types.flat_map(|t| t.fields()) {
            assert!(
                f.kind != ruptime_core::FieldKind::Password
                    || ruptime_plugin::notify_util::SENSITIVE_MONITOR_KEYS
                        .contains(&f.key.as_str()),
                "{} is missing in SENSITIVE_MONITOR_KEYS",
                f.key
            );
        }
    }

    /// The full router with a pool that never connects: routing and layers only.
    fn test_app(web_dir: &str, frame: bool) -> axum::Router {
        let db = sqlx::postgres::PgPoolOptions::new()
            .connect_lazy("postgres://nobody@127.0.0.1:1/none")
            .expect("lazy pool");
        let (events, _) = broadcast::channel(1);
        let (engine, _) = mpsc::unbounded_channel();
        let state = AppState {
            db,
            config: Arc::new(Config {
                database_url: String::new(),
                host: "127.0.0.1".into(),
                port: 0,
                web_dir: web_dir.into(),
                data_dir: ".".into(),
                cookie_secure: false,
            }),
            monitors: Arc::new(MonitorRegistry::from_types([])),
            notifiers: Arc::new(NotifierRegistry::from_providers([])),
            events,
            engine,
            http: reqwest::Client::new(),
        };
        app(state, frame)
    }

    async fn get(app: &axum::Router, uri: &str) -> Response {
        app.clone()
            .oneshot(
                Request::builder()
                    .uri(uri)
                    .body(axum::body::Body::empty())
                    .expect("request"),
            )
            .await
            .expect("response")
    }

    #[tokio::test]
    async fn unknown_api_is_json_404_static_files_served_and_frame_header_set() {
        let dir = std::env::temp_dir().join(format!("ruptime-web-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(dir.join("app.js"), "x").expect("file");
        let app = test_app(&dir.to_string_lossy(), true);
        let res = get(&app, "/api/does/not/exist").await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        assert_eq!(res.headers()[header::X_FRAME_OPTIONS], "SAMEORIGIN");
        assert_eq!(res.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert!(res.headers().contains_key(header::CONTENT_SECURITY_POLICY));
        let body = axum::body::to_bytes(res.into_body(), usize::MAX)
            .await
            .expect("body");
        assert_eq!(&body[..], br#"{"error":"Not found"}"#);
        let res = get(&app, "/app.js").await;
        assert_eq!(res.status(), StatusCode::OK);
        let app = test_app(&dir.to_string_lossy(), false);
        assert!(
            get(&app, "/app.js")
                .await
                .headers()
                .get(header::X_FRAME_OPTIONS)
                .is_none()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// HTTPS with a self-signed PEM pair, then the shutdown future ends `serve` gracefully.
    #[tokio::test]
    async fn https_and_graceful_shutdown() {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
        let ck = rcgen::generate_simple_self_signed(vec!["localhost".into()]).expect("cert");
        let dir = std::env::temp_dir().join(format!("ruptime-tls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let (cert, key) = (dir.join("cert.pem"), dir.join("key.pem"));
        std::fs::write(&cert, ck.cert.pem()).expect("cert file");
        std::fs::write(&key, ck.signing_key.serialize_pem()).expect("key file");
        let tls = axum_server::tls_rustls::RustlsConfig::from_pem_file(&cert, &key)
            .await
            .expect("tls config");
        let handle = axum_server::Handle::new();
        let (stop_tx, stop_rx) = tokio::sync::oneshot::channel::<()>();
        let server = tokio::spawn(serve(
            test_app(".", true),
            "127.0.0.1:0".parse().expect("addr"),
            Some(tls),
            handle.clone(),
            async {
                let _ = stop_rx.await;
            },
        ));
        let addr = handle.listening().await.expect("listening");
        let client = reqwest::Client::builder()
            .danger_accept_invalid_certs(true)
            .build()
            .expect("client");
        let res = client
            .get(format!("https://localhost:{}/api/nope", addr.port()))
            .send()
            .await
            .expect("https request");
        assert_eq!(res.status(), reqwest::StatusCode::NOT_FOUND);
        assert_eq!(res.text().await.expect("body"), r#"{"error":"Not found"}"#);
        stop_tx.send(()).expect("stop");
        tokio::time::timeout(Duration::from_secs(15), server)
            .await
            .expect("server stopped in time")
            .expect("join")
            .expect("serve ok");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn args(a: &[&str]) -> Vec<String> {
        a.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn subcommands() {
        assert!(matches!(parse_args(&[]), Ok(Cmd::Serve)));
        assert!(matches!(parse_args(&args(&["--help"])), Ok(Cmd::Help)));
        assert!(matches!(
            parse_args(&args(&["--version"])),
            Ok(Cmd::Version)
        ));
        assert!(matches!(
            parse_args(&args(&["reset-password", "--username", "bob", "--new-password", "pw123456"])),
            Ok(Cmd::ResetPassword { username: Some(u), password: p }) if u == "bob" && p == "pw123456"
        ));
        assert!(parse_args(&args(&["reset-password"])).is_err());
        assert!(parse_args(&args(&["reset-password", "--new-password"])).is_err());
        assert!(matches!(
            parse_args(&args(&["remove-2fa"])),
            Ok(Cmd::Remove2fa { username: None })
        ));
        assert!(parse_args(&args(&["remove-2fa", "--bogus"])).is_err());
        assert!(parse_args(&args(&["frobnicate"])).is_err());
        assert!(matches!(
            parse_args(&args(&["import-upstream", "kuma.db"])),
            Ok(Cmd::ImportUpstream { source, auth_secret: None }) if source == "kuma.db"
        ));
        assert!(matches!(
            parse_args(&args(&["import-upstream", "kuma.db", "--auth-secret", "s"])),
            Ok(Cmd::ImportUpstream { source, auth_secret: Some(s) }) if source == "kuma.db" && s == "s"
        ));
        assert!(parse_args(&args(&["import-upstream"])).is_err());
        assert!(parse_args(&args(&["import-upstream", "a", "b"])).is_err());
    }

    #[test]
    fn dotenv_lines() {
        let env = parse_dotenv(
            "# comment\nA=1\nexport B = \"two words\"\nC='x=y'\n\nbad line\n=nokey\nD=\n",
        );
        let env: Vec<(&str, &str)> = env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
        assert_eq!(
            env,
            [("A", "1"), ("B", "two words"), ("C", "x=y"), ("D", "")]
        );
    }
}
