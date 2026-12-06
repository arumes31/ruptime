//! Monitor type `sftp`. Upstream: server/monitor-types/sftp.js.
use std::io::ErrorKind;
use std::sync::Arc;
use std::time::{Duration, Instant};

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{Field, Monitor};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use russh::client;
use russh::keys::{PrivateKeyWithHashAlg, decode_secret_key};
use russh_sftp::client::SftpSession;

use crate::util::{cfg_str, elapsed_ms};

pub struct Sftp;

/// Accepts every host key, like upstream (ssh2 without a host verifier).
struct AcceptAll;

impl client::Handler for AcceptAll {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        _key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        Ok(true)
    }
}

/// Upstream `formatSftpError` for socket level failures.
fn format_io_error(e: &std::io::Error, host: &str, port: u16) -> String {
    match e.kind() {
        ErrorKind::ConnectionRefused => {
            format!("Connection refused — {host}:{port} actively rejected the connection")
        }
        ErrorKind::ConnectionReset => format!("Connection reset by remote host {host}:{port}"),
        ErrorKind::NetworkUnreachable | ErrorKind::HostUnreachable => {
            format!("Network unreachable — cannot reach {host}:{port}")
        }
        ErrorKind::TimedOut => {
            format!("Connection timed out — {host}:{port} did not respond in time")
        }
        ErrorKind::UnexpectedEof => {
            format!("Connection failed — {host}:{port} is unreachable or offline")
        }
        _ => e.to_string(),
    }
}

fn format_ssh_error(e: russh::Error, host: &str, port: u16) -> anyhow::Error {
    match e {
        russh::Error::IO(io) => anyhow::anyhow!(format_io_error(&io, host, port)),
        russh::Error::Disconnect | russh::Error::HUP => {
            anyhow::anyhow!("Connection failed — {host}:{port} is unreachable or offline")
        }
        other => anyhow::anyhow!("{other}"),
    }
}

async fn session(m: &Monitor, host: &str, port: u16) -> anyhow::Result<()> {
    // The key is validated before connecting, as upstream does.
    let key = if cfg_str(m, "sshAuthMethod") == "privateKey" {
        let pem = cfg_str(m, "sshPrivateKey");
        if pem.is_empty() {
            anyhow::bail!("SSH private key is required for key-based authentication");
        }
        let pass = cfg_str(m, "sshPassphrase");
        let key = decode_secret_key(&pem, (!pass.is_empty()).then_some(pass.as_str()))
            .map_err(|e| anyhow::anyhow!("Cannot parse privateKey: {e}"))?;
        Some(key)
    } else {
        None
    };

    let addrs = tokio::net::lookup_host((host, port))
        .await
        .map_err(|_| anyhow::anyhow!("Host not found — cannot resolve hostname \"{host}\""))?
        .collect::<Vec<_>>();
    let tcp = tokio::net::TcpStream::connect(addrs.as_slice())
        .await
        .map_err(|e| anyhow::anyhow!(format_io_error(&e, host, port)))?;
    let config = Arc::new(client::Config::default());
    let mut handle = client::connect_stream(config, tcp, AcceptAll)
        .await
        .map_err(|e| format_ssh_error(e, host, port))?;

    let user = cfg_str(m, "sshUsername");
    let auth = match key {
        Some(key) => {
            let hash = handle
                .best_supported_rsa_hash()
                .await
                .map_err(|e| format_ssh_error(e, host, port))?
                .flatten();
            handle
                .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), hash))
                .await
        }
        None => {
            handle
                .authenticate_password(user, cfg_str(m, "sshPassword"))
                .await
        }
    }
    .map_err(|e| format_ssh_error(e, host, port))?;
    if !auth.success() {
        anyhow::bail!("All configured authentication methods failed");
    }

    let channel = handle
        .channel_open_session()
        .await
        .map_err(|e| format_ssh_error(e, host, port))?;
    channel
        .request_subsystem(true, "sftp")
        .await
        .map_err(|e| format_ssh_error(e, host, port))?;
    let sftp = SftpSession::new(channel.into_stream()).await?;
    let path = cfg_str(m, "sftpPath");
    let result = if path.is_empty() {
        Ok(())
    } else {
        match sftp.try_exists(path.as_str()).await {
            Ok(true) => Ok(()),
            Ok(false) => Err(anyhow::anyhow!(
                "Path \"{path}\" does not exist on the SFTP server"
            )),
            Err(e) => Err(anyhow::anyhow!("{e}")),
        }
    };
    // Teardown errors are irrelevant, upstream only logs them.
    let _ = sftp.close().await;
    let _ = handle
        .disconnect(russh::Disconnect::ByApplication, "", "en")
        .await;
    result
}

#[async_trait]
impl MonitorType for Sftp {
    fn id(&self) -> &'static str {
        "sftp"
    }
    fn name(&self) -> &'static str {
        "SFTP"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("sshUsername", "Username").required(),
            Field::select(
                "sshAuthMethod",
                "Authentication Method",
                &[("password", "Password"), ("privateKey", "SSH Private Key")],
            )
            .default_value("password"),
            Field::password("sshPassword", "Password")
                .show_when("sshAuthMethod", &["password", ""]),
            Field::textarea("sshPrivateKey", "SSH Private Key")
                .placeholder("-----BEGIN OPENSSH PRIVATE KEY-----")
                .help("OpenSSH or PEM private key.")
                .show_when("sshAuthMethod", &["privateKey"]),
            Field::password("sshPassphrase", "Passphrase")
                .help("Optional passphrase of an encrypted private key.")
                .show_when("sshAuthMethod", &["privateKey"]),
            Field::text("sftpPath", "SFTP Path to Check")
                .placeholder("/path/to/check (optional)")
                .help("When set, the check fails if this path does not exist on the server."),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let m = &ctx.monitor;
        let host = m.hostname.clone().unwrap_or_default();
        let port = m
            .port
            .map_or(Ok(22), u16::try_from)
            .map_err(|_| anyhow::anyhow!("Invalid port"))?;
        let secs = if m.timeout > 0.0 { m.timeout } else { 10.0 };
        let start = Instant::now();
        tokio::time::timeout(Duration::from_secs_f64(secs), session(m, &host, port))
            .await
            .map_err(|_| {
                anyhow::anyhow!("Connection timed out — {host}:{port} did not respond in time")
            })??;
        Ok(CheckResult::up(
            "SFTP connection successful",
            Some(elapsed_ms(start)),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn ctx(config: serde_json::Value, port: i32) -> CheckContext {
        CheckContext {
            monitor: Monitor {
                kind: "sftp".into(),
                hostname: Some("127.0.0.1".into()),
                port: Some(port),
                timeout: 5.0,
                config: config.as_object().cloned().unwrap_or_default(),
                ..Default::default()
            },
            http: reqwest::Client::new(),
            proxy: None,
            docker_host: None,
            remote_browser: None,
            children: vec![],
            child_names: vec![],
            children_paused: 0,
            data_dir: String::new(),
            settings: Default::default(),
            state: None,
            last_heartbeat: None,
            now: chrono::Utc::now(),
        }
    }

    #[tokio::test]
    async fn refused_connection_message() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        drop(l);
        let e = Sftp
            .check(&ctx(
                json!({"sshUsername": "u", "sshPassword": "p"}),
                i32::from(port),
            ))
            .await
            .unwrap_err();
        assert_eq!(
            e.to_string(),
            format!("Connection refused — 127.0.0.1:{port} actively rejected the connection")
        );
    }

    #[tokio::test]
    async fn private_key_required_and_validated() {
        let e = Sftp
            .check(&ctx(
                json!({"sshUsername": "u", "sshAuthMethod": "privateKey"}),
                1,
            ))
            .await
            .unwrap_err();
        assert_eq!(
            e.to_string(),
            "SSH private key is required for key-based authentication"
        );
        let cfg = json!({"sshUsername": "u", "sshAuthMethod": "privateKey", "sshPrivateKey": "not a key"});
        let e = Sftp.check(&ctx(cfg, 1)).await.unwrap_err();
        assert!(e.to_string().starts_with("Cannot parse privateKey"), "{e}");
    }
}
