//! Cloudflare tunnel (upstream socket-handlers/cloudflared-socket-handler.js + node-cloudflared-tunnel):
//! runs `cloudflared tunnel --no-autoupdate run --token <token>` as a child process. REST instead of
//! socket events; the state is polled with GET /api/cloudflared.
use std::process::Stdio;
use std::sync::Mutex;

use axum::extract::State;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use ruptime_state::AppState;
use serde_json::{Value, json};
use sqlx::PgPool;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::sync::oneshot;

use crate::system::setting_str;
use crate::{Auth, Body, Result, bad};

const SETTING: &str = "cloudflaredTunnelToken";
const BINARY: &str = "cloudflared";

#[derive(Default)]
struct Tunnel {
    running: bool,
    message: String,
    error_message: String,
    /// Stops the current child; `Some` from start until stop is requested or the child exits.
    stop: Option<oneshot::Sender<()>>,
    /// Bumped per spawned child, so a finishing old child cannot clear a newer one's state.
    generation: u64,
}

impl Tunnel {
    /// Claims the slot for a new child; `None` while one is still owned.
    fn reserve(&mut self, stop: oneshot::Sender<()>) -> Option<u64> {
        if self.stop.is_some() {
            return None;
        }
        self.generation += 1;
        self.running = true;
        self.message = "Starting cloudflared".into();
        self.stop = Some(stop);
        Some(self.generation)
    }

    /// The child of `generation` has exited.
    fn finish(&mut self, generation: u64) {
        if self.generation == generation {
            self.running = false;
            self.stop = None;
            self.message = "Stopped cloudflared".into();
        }
    }
}

static TUNNEL: Mutex<Tunnel> = Mutex::new(Tunnel {
    running: false,
    message: String::new(),
    error_message: String::new(),
    stop: None,
    generation: 0,
});

fn with<T>(f: impl FnOnce(&mut Tunnel) -> T) -> Option<T> {
    TUNNEL.lock().ok().map(|mut t| f(&mut t))
}

fn set_error(msg: impl Into<String>) {
    with(|t| t.error_message = msg.into());
}

pub(crate) fn routes<A: Auth>() -> Router<AppState> {
    Router::new()
        .route("/api/cloudflared", get(status_h::<A>))
        .route("/api/cloudflared/start", post(start_h::<A>))
        .route("/api/cloudflared/stop", post(stop_h::<A>))
        .route("/api/cloudflared/token", delete(remove_token_h::<A>))
}

/// node-cloudflared-tunnel `token` setter: trims and takes the word after `install` when a whole
/// `cloudflared service install <token>` command was pasted.
fn normalize_token(token: &str) -> String {
    let words: Vec<&str> = token.trim().split(' ').collect();
    let mut out = token.trim();
    for pair in words.windows(2) {
        if pair[0] == "install" {
            out = pair[1];
        }
    }
    out.to_string()
}

/// command-exists: `cloudflared` is an executable file on PATH.
fn installed() -> bool {
    let Some(path) = std::env::var_os("PATH") else {
        return false;
    };
    let names: &[&str] = if cfg!(windows) {
        &[
            "cloudflared.exe",
            "cloudflared.cmd",
            "cloudflared.bat",
            "cloudflared",
        ]
    } else {
        &["cloudflared"]
    };
    std::env::split_paths(&path).any(|dir| names.iter().any(|n| dir.join(n).is_file()))
}

/// Upstream CloudflaredTunnel.start; problems end up in `errorMessage`, like upstream.
pub fn start(token: Option<&str>) {
    let token = token.map(normalize_token).filter(|t| !t.is_empty());
    if with(|t| t.stop.is_some()).unwrap_or(true) {
        set_error("Already started");
        return;
    }
    if !installed() {
        set_error(format!("Cloudflared error: {BINARY} is not found"));
        return;
    }
    let Some(token) = token else {
        set_error("Cloudflared error: Token is not set");
        return;
    };
    let (stop_tx, mut stop_rx) = oneshot::channel();
    // Check, reserve and spawn under one lock so two concurrent starts cannot both spawn.
    let Ok(mut t) = TUNNEL.lock() else {
        return;
    };
    let Some(generation) = t.reserve(stop_tx) else {
        t.error_message = "Already started".into();
        return;
    };
    // The token goes through the environment (cloudflared reads TUNNEL_TOKEN), so it is not in `ps`.
    let child = tokio::process::Command::new(BINARY)
        .args(["tunnel", "--no-autoupdate", "run"])
        .env("TUNNEL_TOKEN", &token)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn();
    let mut child = match child {
        Ok(c) => c,
        Err(e) => {
            t.finish(generation);
            t.error_message = if e.kind() == std::io::ErrorKind::NotFound {
                format!("Cloudflared error: {BINARY} is not found")
            } else {
                format!("Cloudflared error: {e}")
            };
            return;
        }
    };
    drop(t);
    let stderr = child.stderr.take();
    tokio::spawn(async move {
        // Upstream emits every stderr chunk as the error message (cloudflared logs to stderr).
        let lines = async {
            if let Some(stderr) = stderr {
                let mut lines = BufReader::new(stderr).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    tracing::info!(target: "cloudflared", "{line}");
                    with(|t| {
                        if t.generation == generation {
                            t.error_message = line;
                        }
                    });
                }
            }
            std::future::pending::<()>().await;
        };
        let stopped = tokio::select! {
            _ = child.wait() => false,
            _ = &mut stop_rx => true,
            () = lines => false,
        };
        // shortcut: kills instead of upstream's SIGINT; cloudflared has no state to flush.
        if stopped && let Err(e) = child.kill().await {
            tracing::warn!(target: "cloudflared", "cannot stop cloudflared: {e}");
        }
        with(|t| t.finish(generation));
    });
}

/// Upstream CloudflaredTunnel.stop.
pub fn stop() {
    with(|t| {
        t.message = "Stopping cloudflared".into();
        if let Some(tx) = t.stop.take() {
            let _ = tx.send(());
        }
    });
}

/// Stops the tunnel and waits (up to 5 s) until the child has exited, for server shutdown.
pub async fn shutdown() {
    if !with(|t| t.running).unwrap_or(false) {
        return;
    }
    tracing::info!(target: "cloudflared", "Stop cloudflared");
    stop();
    for _ in 0..50 {
        if !with(|t| t.running).unwrap_or(false) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

/// Upstream autoStart: a token from env overrides (and is saved to) the setting; otherwise the saved one.
pub async fn autostart(db: &PgPool, env_token: Option<String>) -> anyhow::Result<()> {
    let token = match env_token.filter(|t| !t.trim().is_empty()) {
        Some(t) => {
            ruptime_state::set_setting(db, SETTING, &Value::String(t.clone())).await?;
            tracing::info!(target: "cloudflared", "Use cloudflared token from env var");
            Some(t)
        }
        None => setting_str(db, SETTING)
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?,
    };
    if let Some(token) = token {
        tracing::info!(target: "cloudflared", "Start cloudflared");
        start(Some(&token));
    }
    Ok(())
}

async fn status(db: &PgPool) -> Result<Json<Value>> {
    let token = setting_str(db, SETTING).await?;
    let (running, message, error_message) =
        with(|t| (t.running, t.message.clone(), t.error_message.clone())).unwrap_or_default();
    Ok(Json(json!({
        "installed": installed(),
        "running": running,
        "token": token,
        "message": message,
        "errorMessage": error_message,
    })))
}

async fn status_h<A: Auth>(_: A, State(s): State<AppState>) -> Result<Json<Value>> {
    status(&s.db).await
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct StartBody {
    token: Option<String>,
}

async fn start_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Body(b): Body<StartBody>,
) -> Result<Json<Value>> {
    let token = b.token.filter(|t| !t.is_empty());
    if let Some(t) = &token {
        ruptime_state::set_setting(&s.db, SETTING, &Value::String(t.clone())).await?;
    }
    start(token.as_deref());
    status(&s.db).await
}

#[derive(serde::Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct StopBody {
    current_password: String,
}

async fn stop_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    headers: HeaderMap,
    Body(b): Body<StopBody>,
) -> Result<Json<Value>> {
    let auth_disabled =
        ruptime_state::get_setting(&s.db, "disableAuth").await? == Some(Value::Bool(true));
    if !auth_disabled
        && let Err(msg) =
            ruptime_auth::double_check_password(&s.db, &headers, &b.current_password).await?
    {
        return Err(bad(msg));
    }
    stop();
    status(&s.db).await
}

async fn remove_token_h<A: Auth>(_: A, State(s): State<AppState>) -> Result<StatusCode> {
    ruptime_state::set_setting(&s.db, SETTING, &Value::String(String::new())).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_old_child_exiting_keeps_the_new_one() {
        let mut t = Tunnel::default();
        let (tx1, _rx1) = oneshot::channel();
        let g1 = t.reserve(tx1).expect("first start");
        let (tx2, _rx2) = oneshot::channel();
        assert!(t.reserve(tx2).is_none(), "second start while running");
        // Stop takes the sender; a quick Start then claims a new generation.
        assert!(t.stop.take().is_some());
        let (tx3, _rx3) = oneshot::channel();
        let g2 = t.reserve(tx3).expect("start after stop");
        assert_ne!(g1, g2);
        t.finish(g1);
        assert!(
            t.running && t.stop.is_some(),
            "old exit leaves the new child alone"
        );
        t.finish(g2);
        assert!(!t.running && t.stop.is_none());
        assert_eq!(t.message, "Stopped cloudflared");
    }

    #[test]
    fn token_from_pasted_install_command() {
        assert_eq!(normalize_token("  abc  "), "abc");
        assert_eq!(
            normalize_token("cloudflared.exe service install eyJhIjoi"),
            "eyJhIjoi"
        );
        assert_eq!(
            normalize_token("sudo cloudflared service install"),
            "sudo cloudflared service install"
        );
    }
}
