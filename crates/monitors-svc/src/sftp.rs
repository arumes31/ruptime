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

/// Accepts only the host key whose SHA-256 fingerprint is configured (upstream accepts any key, which
/// lets an impersonating server collect the password). Remembers what the server offered for the error.
struct PinnedKey {
    expected: String,
    seen: Arc<std::sync::Mutex<Option<String>>>,
}

/// "SHA256:<base64>" of a host key or of a certificate's key.
fn fingerprint(key: &russh::keys::PublicKeyOrCertificate) -> String {
    use russh::keys::PublicKeyOrCertificate as K;
    let data = match key {
        K::PublicKey { key, .. } => key.key_data(),
        K::Certificate(c) => c.public_key(),
    };
    data.fingerprint(russh::keys::HashAlg::Sha256).to_string()
}

/// Configured fingerprints may come with or without the "SHA256:" prefix and trailing "=".
fn same_fingerprint(expected: &str, seen: &str) -> bool {
    let norm = |s: &str| {
        s.trim()
            .trim_start_matches("SHA256:")
            .trim_end_matches('=')
            .to_string()
    };
    !norm(expected).is_empty() && norm(expected) == norm(seen)
}

impl client::Handler for PinnedKey {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let fp = fingerprint(key);
        let ok = same_fingerprint(&self.expected, &fp);
        if let Ok(mut s) = self.seen.lock() {
            *s = Some(fp);
        }
        Ok(ok)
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
    let seen = Arc::new(std::sync::Mutex::new(None));
    let pinned = PinnedKey {
        expected: cfg_str(m, "sshHostKey"),
        seen: seen.clone(),
    };
    let mut handle = match client::connect_stream(config, tcp, pinned).await {
        Ok(h) => h,
        Err(russh::Error::UnknownKey) => {
            let offered = seen.lock().ok().and_then(|s| s.clone()).unwrap_or_default();
            if cfg_str(m, "sshHostKey").is_empty() {
                anyhow::bail!(
                    "Host key not verified: set \"Host key fingerprint\" to {offered} after checking it on the server (ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub)"
                );
            }
            anyhow::bail!(
                "Host key mismatch: the server offered {offered}, which is not the configured fingerprint"
            );
        }
        Err(e) => return Err(format_ssh_error(e, host, port)),
    };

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
            Field::text("sshHostKey", "Host key fingerprint")
                .placeholder("SHA256:...")
                .help("SHA-256 fingerprint of the server's host key (ssh-keygen -lf <host key>.pub). Required: the check refuses unknown servers before sending credentials, and its error shows the fingerprint the server offered."),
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

    #[test]
    fn fingerprints_compare_with_or_without_prefix() {
        let fp = "SHA256:47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU";
        assert!(same_fingerprint(fp, fp));
        assert!(same_fingerprint(
            " 47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU= ",
            fp
        ));
        assert!(!same_fingerprint("", fp));
        assert!(!same_fingerprint("SHA256:other", fp));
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
