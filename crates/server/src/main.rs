//! ruptime server binary. OWNER: orchestrator.
use std::sync::Arc;

use ruptime_plugin::{MonitorRegistry, NotifierRegistry};
use ruptime_state::{AppState, Config};
use tokio::sync::{broadcast, mpsc};
use tower_http::services::{ServeDir, ServeFile};

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    // Both ring and aws-lc-rs are linked; pick one process-wide so rustls never has to guess.
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    let config = Config::from_env()?;
    let db = ruptime_state::connect(&config.database_url).await?;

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

    let index = format!("{}/index.html", config.web_dir);
    let app = axum::Router::new()
        .merge(ruptime_auth::router())
        .merge(ruptime_api::router())
        .merge(ruptime_public::router())
        .with_state(state)
        // SPA: unknown paths serve index.html so the client router handles them.
        .fallback_service(ServeDir::new(&config.web_dir).fallback(ServeFile::new(index)))
        .layer(tower_http::compression::CompressionLayer::new())
        .layer(tower_http::trace::TraceLayer::new_for_http());

    let addr = format!("{}:{}", config.host, config.port);
    tracing::info!("listening on http://{addr}");
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await?;
    Ok(())
}
