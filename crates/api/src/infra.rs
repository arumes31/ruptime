//! Proxies, Docker hosts and remote browsers (upstream proxy.js, docker.js, remote-browser.js + socket handlers).
use std::sync::Arc;
use std::time::Duration;

use crate::Path;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use ruptime_core::{DockerHost, Proxy, RemoteBrowser};
use ruptime_state::{AppState, EngineCmd};
use sqlx::PgConnection;

use crate::{Auth, Body, Msg, Result, bad, engine, not_found};

pub(crate) fn routes<A: Auth>() -> Router<AppState> {
    Router::new()
        .route(
            "/api/proxies",
            get(list_proxies_h::<A>).post(create_proxy_h::<A>),
        )
        .route(
            "/api/proxies/{id}",
            put(update_proxy_h::<A>).delete(delete_proxy_h::<A>),
        )
        .route(
            "/api/docker-hosts",
            get(list_docker_h::<A>).post(create_docker_h::<A>),
        )
        .route("/api/docker-hosts/test", post(test_docker_h::<A>))
        .route(
            "/api/docker-hosts/{id}",
            put(update_docker_h::<A>).delete(delete_docker_h::<A>),
        )
        .route(
            "/api/remote-browsers",
            get(list_browsers_h::<A>).post(create_browser_h::<A>),
        )
        .route("/api/remote-browsers/test", post(test_browser_h::<A>))
        .route(
            "/api/remote-browsers/{id}",
            put(update_browser_h::<A>).delete(delete_browser_h::<A>),
        )
}

/// Restart the active monitors that use a proxy / docker host / remote browser so they pick up the change.
async fn restart_users(state: &AppState, column: &str, id: i64) -> Result<()> {
    let ids: Vec<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM monitors WHERE active AND {column} = $1"
    )))
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    for m in ids {
        engine(state, EngineCmd::Restart(m));
    }
    Ok(())
}

/// Delete a row; monitors referencing it get NULL (FK ON DELETE SET NULL) and are restarted.
async fn delete_row(
    state: &AppState,
    table: &str,
    column: &str,
    id: i64,
    missing: &str,
) -> Result<StatusCode> {
    let users: Vec<i64> = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT id FROM monitors WHERE active AND {column} = $1"
    )))
    .bind(id)
    .fetch_all(&state.db)
    .await?;
    let res = sqlx::query(sqlx::AssertSqlSafe(format!(
        "DELETE FROM {table} WHERE id = $1"
    )))
    .bind(id)
    .execute(&state.db)
    .await?;
    if res.rows_affected() == 0 {
        return Err(not_found(missing));
    }
    for m in users {
        engine(state, EngineCmd::Restart(m));
    }
    Ok(StatusCode::NO_CONTENT)
}

// ---------- proxies ----------

const PROXY_PROTOCOLS: [&str; 6] = ["http", "https", "socks", "socks5", "socks5h", "socks4"];

type ProxyRow = (
    i64,
    String,
    String,
    i32,
    bool,
    Option<String>,
    Option<String>,
    bool,
);

pub(crate) async fn list_proxies(conn: &mut PgConnection) -> Result<Vec<Proxy>> {
    let rows: Vec<ProxyRow> =
        sqlx::query_as("SELECT id, protocol, host, port, auth, username, password, is_default FROM proxies ORDER BY id")
            .fetch_all(conn)
            .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, protocol, host, port, auth, username, password, is_default)| Proxy {
                id,
                protocol,
                host,
                port,
                auth,
                username,
                password,
                is_default,
                apply_existing: false,
            },
        )
        .collect())
}

pub(crate) fn validate_proxy(p: &Proxy) -> Result<()> {
    if !PROXY_PROTOCOLS.contains(&p.protocol.as_str()) {
        return Err(bad(format!(
            "Unsupported proxy protocol \"{}\". Supported protocols are {}.",
            p.protocol,
            PROXY_PROTOCOLS.join(", ")
        )));
    }
    if p.host.trim().is_empty() {
        return Err(bad("Proxy host is required"));
    }
    if !(1..=65535).contains(&p.port) {
        return Err(bad("Invalid port"));
    }
    Ok(())
}

/// Upstream Proxy.save: one default proxy at a time; `apply_existing` sets it on every monitor.
pub(crate) async fn save_proxy(
    conn: &mut PgConnection,
    p: &Proxy,
    id: Option<i64>,
) -> Result<Proxy> {
    validate_proxy(p)?;
    if p.is_default {
        sqlx::query("UPDATE proxies SET is_default = FALSE WHERE is_default")
            .execute(&mut *conn)
            .await?;
    }
    let q = match id {
        None => sqlx::query_scalar(
            "INSERT INTO proxies (protocol, host, port, auth, username, password, is_default) \
             VALUES ($1,$2,$3,$4,$5,$6,$7) RETURNING id",
        ),
        Some(_) => sqlx::query_scalar(
            "UPDATE proxies SET protocol=$1, host=$2, port=$3, auth=$4, username=$5, password=$6, is_default=$7 \
             WHERE id=$8 RETURNING id",
        ),
    };
    let q = q
        .bind(&p.protocol)
        .bind(p.host.trim())
        .bind(p.port)
        .bind(p.auth)
        .bind(&p.username)
        .bind(&p.password)
        .bind(p.is_default);
    let id: i64 = match id {
        Some(id) => q.bind(id),
        None => q,
    }
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| not_found("proxy not found"))?;
    if p.apply_existing {
        sqlx::query("UPDATE monitors SET proxy_id = $1")
            .bind(id)
            .execute(&mut *conn)
            .await?;
    }
    Ok(Proxy {
        id,
        apply_existing: false,
        host: p.host.trim().to_string(),
        ..p.clone()
    })
}

async fn save_proxy_h(s: &AppState, p: Proxy, id: Option<i64>) -> Result<Json<Proxy>> {
    let mut tx = s.db.begin().await?;
    let saved = save_proxy(&mut tx, &p, id).await?;
    tx.commit().await?;
    restart_users(s, "proxy_id", saved.id).await?;
    Ok(Json(saved))
}

async fn list_proxies_h<A: Auth>(_: A, State(s): State<AppState>) -> Result<Json<Vec<Proxy>>> {
    Ok(Json(list_proxies(&mut *s.db.acquire().await?).await?))
}

async fn create_proxy_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Body(p): Body<Proxy>,
) -> Result<Json<Proxy>> {
    save_proxy_h(&s, p, None).await
}

async fn update_proxy_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Body(p): Body<Proxy>,
) -> Result<Json<Proxy>> {
    save_proxy_h(&s, p, Some(id)).await
}

async fn delete_proxy_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    delete_row(&s, "proxies", "proxy_id", id, "proxy not found").await
}

// ---------- docker hosts ----------

pub(crate) async fn list_docker(conn: &mut PgConnection) -> Result<Vec<DockerHost>> {
    let rows: Vec<(i64, String, String, String)> =
        sqlx::query_as("SELECT id, name, docker_type, docker_daemon FROM docker_hosts ORDER BY id")
            .fetch_all(conn)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, docker_type, docker_daemon)| DockerHost {
            id,
            name,
            docker_type,
            docker_daemon,
        })
        .collect())
}

fn validate_docker(d: &DockerHost) -> Result<()> {
    if !matches!(d.docker_type.as_str(), "socket" | "tcp") {
        return Err(bad("Docker type must be socket or tcp"));
    }
    if d.name.trim().is_empty() || d.docker_daemon.trim().is_empty() {
        return Err(bad("Please input all fields"));
    }
    Ok(())
}

pub(crate) async fn save_docker(
    conn: &mut PgConnection,
    d: &DockerHost,
    id: Option<i64>,
) -> Result<DockerHost> {
    validate_docker(d)?;
    let q = match id {
        None => sqlx::query_scalar(
            "INSERT INTO docker_hosts (name, docker_type, docker_daemon) VALUES ($1,$2,$3) RETURNING id",
        ),
        Some(_) => sqlx::query_scalar(
            "UPDATE docker_hosts SET name=$1, docker_type=$2, docker_daemon=$3 WHERE id=$4 RETURNING id",
        ),
    };
    let q = q.bind(&d.name).bind(&d.docker_type).bind(&d.docker_daemon);
    let id: i64 = match id {
        Some(id) => q.bind(id),
        None => q,
    }
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| not_found("docker host not found"))?;
    Ok(DockerHost { id, ..d.clone() })
}

async fn save_docker_h(s: &AppState, d: DockerHost, id: Option<i64>) -> Result<Json<DockerHost>> {
    let mut conn = s.db.acquire().await?;
    let saved = save_docker(&mut conn, &d, id).await?;
    drop(conn); // release the slot before restart_users takes another
    restart_users(s, "docker_host_id", saved.id).await?;
    Ok(Json(saved))
}

async fn list_docker_h<A: Auth>(_: A, State(s): State<AppState>) -> Result<Json<Vec<DockerHost>>> {
    Ok(Json(list_docker(&mut *s.db.acquire().await?).await?))
}

async fn create_docker_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Body(d): Body<DockerHost>,
) -> Result<Json<DockerHost>> {
    save_docker_h(&s, d, None).await
}

async fn update_docker_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Body(d): Body<DockerHost>,
) -> Result<Json<DockerHost>> {
    save_docker_h(&s, d, Some(id)).await
}

async fn delete_docker_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    delete_row(
        &s,
        "docker_hosts",
        "docker_host_id",
        id,
        "docker host not found",
    )
    .await
}

/// Upstream DockerHost.testDockerHost (socket, named pipe or tcp), shared with the docker monitor type.
pub(crate) async fn test_docker(d: &DockerHost) -> Result<Msg> {
    validate_docker(d)?;
    let msg = match ruptime_monitors_svc::docker::test_docker_host(d)
        .await
        .map_err(|e| bad(format!("{e:#}")))?
    {
        0 => "Connected Successfully, but there are no containers?".to_string(),
        n => format!("Connected Successfully. Amount of containers: {n}"),
    };
    Ok(Msg { msg })
}

// ---------- remote browsers ----------

pub(crate) async fn list_browsers(conn: &mut PgConnection) -> Result<Vec<RemoteBrowser>> {
    let rows: Vec<(i64, String, String)> =
        sqlx::query_as("SELECT id, name, url FROM remote_browsers ORDER BY id")
            .fetch_all(conn)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, url)| RemoteBrowser { id, name, url })
        .collect())
}

fn validate_browser(b: &RemoteBrowser) -> Result<()> {
    if b.name.trim().is_empty() {
        return Err(bad("Please input all fields"));
    }
    let url = url_scheme(&b.url);
    if url != "ws" && url != "wss" {
        return Err(bad("Remote browser URL must start with ws:// or wss://"));
    }
    Ok(())
}

fn url_scheme(url: &str) -> String {
    url.split_once("://")
        .map(|(s, _)| s.to_ascii_lowercase())
        .unwrap_or_default()
}

pub(crate) async fn save_browser(
    conn: &mut PgConnection,
    b: &RemoteBrowser,
    id: Option<i64>,
) -> Result<RemoteBrowser> {
    validate_browser(b)?;
    let q = match id {
        None => sqlx::query_scalar(
            "INSERT INTO remote_browsers (name, url) VALUES ($1,$2) RETURNING id",
        ),
        Some(_) => sqlx::query_scalar(
            "UPDATE remote_browsers SET name=$1, url=$2 WHERE id=$3 RETURNING id",
        ),
    };
    let q = q.bind(&b.name).bind(b.url.trim());
    let id: i64 = match id {
        Some(id) => q.bind(id),
        None => q,
    }
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| not_found("Remote browser not found"))?;
    Ok(RemoteBrowser {
        id,
        url: b.url.trim().to_string(),
        ..b.clone()
    })
}

async fn save_browser_h(
    s: &AppState,
    b: RemoteBrowser,
    id: Option<i64>,
) -> Result<Json<RemoteBrowser>> {
    let mut conn = s.db.acquire().await?;
    let saved = save_browser(&mut conn, &b, id).await?;
    drop(conn); // release the slot before restart_users takes another
    restart_users(s, "remote_browser_id", saved.id).await?;
    Ok(Json(saved))
}

/// Upstream testRemoteBrowser: success means the browser endpoint accepted the connection.
pub(crate) async fn test_browser(b: &RemoteBrowser) -> Result<Msg> {
    validate_browser(b)?;
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    // Explicit provider: the workspace enables both ring and aws-lc-rs, so rustls cannot pick a default.
    let tls = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|e| crate::Error::Internal(e.into()))?
    .with_root_certificates(roots)
    .with_no_client_auth();
    let connect = tokio_tungstenite::connect_async_tls_with_config(
        b.url.trim(),
        None,
        false,
        Some(tokio_tungstenite::Connector::Rustls(Arc::new(tls))),
    );
    let (mut ws, _) = tokio::time::timeout(Duration::from_secs(10), connect)
        .await
        .map_err(|_| bad("Connection to remote browser timed out."))?
        .map_err(|e| bad(e.to_string()))?;
    let _ = ws.close(None).await;
    Ok(Msg {
        msg: "Connected Successfully.".into(),
    })
}

async fn list_browsers_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
) -> Result<Json<Vec<RemoteBrowser>>> {
    Ok(Json(list_browsers(&mut *s.db.acquire().await?).await?))
}

async fn create_browser_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Body(b): Body<RemoteBrowser>,
) -> Result<Json<RemoteBrowser>> {
    save_browser_h(&s, b, None).await
}

async fn update_browser_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Body(b): Body<RemoteBrowser>,
) -> Result<Json<RemoteBrowser>> {
    save_browser_h(&s, b, Some(id)).await
}

async fn delete_browser_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    delete_row(
        &s,
        "remote_browsers",
        "remote_browser_id",
        id,
        "Remote browser not found",
    )
    .await
}

async fn test_docker_h<A: Auth>(_: A, Body(d): Body<DockerHost>) -> Result<Json<Msg>> {
    Ok(Json(test_docker(&d).await?))
}

async fn test_browser_h<A: Auth>(_: A, Body(b): Body<RemoteBrowser>) -> Result<Json<Msg>> {
    Ok(Json(test_browser(&b).await?))
}
