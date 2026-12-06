//! Monitor type `docker`. Upstream: server/model/monitor.js (docker branch), server/docker.js.
use std::time::Duration;

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{DockerHost, Field, Status};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::util::{cfg_str, interval_deadline};

pub struct Docker;

/// HTTP/1.0 GET over an already connected stream; returns (status, body).
async fn raw_get<S: AsyncRead + AsyncWrite + Unpin>(
    mut s: S,
    path: &str,
) -> anyhow::Result<(u16, Vec<u8>)> {
    s.write_all(
        format!("GET {path} HTTP/1.0\r\nHost: localhost\r\nAccept: */*\r\n\r\n").as_bytes(),
    )
    .await?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).await?;
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| anyhow::anyhow!("Invalid HTTP response"))?;
    let head = String::from_utf8_lossy(&buf[..split]);
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .ok_or_else(|| anyhow::anyhow!("Invalid HTTP response"))?;
    Ok((status, buf[split + 4..].to_vec()))
}

#[cfg(unix)]
async fn socket_get(path: &str, req: &str) -> anyhow::Result<(u16, Vec<u8>)> {
    let path = path.strip_prefix("unix://").unwrap_or(path);
    raw_get(tokio::net::UnixStream::connect(path).await?, req).await
}

#[cfg(windows)]
async fn socket_get(path: &str, req: &str) -> anyhow::Result<(u16, Vec<u8>)> {
    // Accept both `\\.\pipe\docker_engine` and Docker's `npipe:////./pipe/docker_engine` spelling.
    let pipe = path
        .strip_prefix("npipe://")
        .unwrap_or(path)
        .replace('/', "\\");
    let pipe = format!("\\\\{}", pipe.trim_start_matches('\\'));
    raw_get(
        tokio::net::windows::named_pipe::ClientOptions::new().open(pipe)?,
        req,
    )
    .await
}

/// Upstream `DockerHost.patchDockerURL`.
fn patch_docker_url(url: &str) -> String {
    url.replace("tcp://", "http://")
}

/// Upstream `DockerHost.getHttpsAgentOptions`: when `ca.pem`, `cert.pem` and `key.pem` all exist in
/// `<DOCKER_TLS_DIR_PATH or <data_dir>/docker-tls>/<hostname of the daemon URL>/`, the client presents that certificate and
/// trusts only that CA. The server certificate is always verified (the monitor's "ignore TLS" does
/// not apply to Docker hosts, as upstream); `tcp://` URLs are plain HTTP.
async fn tcp_client(base: &str, data_dir: &str) -> anyhow::Result<reqwest::Client> {
    let builder = reqwest::Client::builder();
    let host = url::Url::parse(base)?
        .host_str()
        .unwrap_or_default()
        .to_string();
    let dir = std::env::var_os("DOCKER_TLS_DIR_PATH")
        .filter(|v| !v.is_empty())
        .map_or_else(
            || std::path::Path::new(data_dir).join("docker-tls"),
            std::path::PathBuf::from,
        )
        .join(host);
    // upstream's doc comment mentions DOCKER_TLS_FILE_NAME_* overrides, its code does not read them
    let (ca, cert, key) = (
        dir.join("ca.pem"),
        dir.join("cert.pem"),
        dir.join("key.pem"),
    );
    let exists =
        |p: std::path::PathBuf| async move { tokio::fs::try_exists(&p).await.unwrap_or(false) };
    if !(exists(ca.clone()).await && exists(cert.clone()).await && exists(key.clone()).await) {
        return Ok(builder.build()?);
    }
    let mut identity = tokio::fs::read(&cert).await?;
    identity.push(b'\n');
    identity.extend(tokio::fs::read(&key).await?);
    Ok(builder
        .tls_certs_only(reqwest::Certificate::from_pem_bundle(
            &tokio::fs::read(&ca).await?,
        )?)
        .identity(reqwest::Identity::from_pem(&identity)?)
        .build()?)
}

/// GET a Docker Engine API path on the configured host; non-2xx is an error like axios'.
async fn docker_get(
    host: &DockerHost,
    path: &str,
    timeout: Duration,
    data_dir: &str,
) -> anyhow::Result<Value> {
    let fut = async {
        match host.docker_type.as_str() {
            "socket" => socket_get(&host.docker_daemon, path).await,
            "tcp" => {
                let base = patch_docker_url(&host.docker_daemon);
                let res = tcp_client(&base, data_dir)
                    .await?
                    .get(format!("{}{path}", base.trim_end_matches('/')))
                    .header("Accept", "*/*")
                    .send()
                    .await
                    .map_err(|e| anyhow::anyhow!("{:#}", anyhow::Error::from(e.without_url())))?;
                Ok((res.status().as_u16(), res.bytes().await?.to_vec()))
            }
            other => anyhow::bail!("Unknown docker host type: {other}"),
        }
    };
    let (status, body) = tokio::time::timeout(timeout, fut)
        .await
        .map_err(|_| anyhow::anyhow!("Connection to Docker daemon timed out."))??;
    if !(200..300).contains(&status) {
        anyhow::bail!("Request failed with status code {status}");
    }
    Ok(serde_json::from_slice(&body)?)
}

/// Upstream `DockerHost.testDockerHost` plus the `testDockerHost` socket handler's message.
/// `data_dir` is `Config.data_dir` (client certificates, see [`tcp_client`]).
pub async fn test_host(host: &DockerHost, data_dir: &str) -> anyhow::Result<String> {
    let data = docker_get(
        host,
        "/containers/json?all=true",
        Duration::from_secs(5),
        data_dir,
    )
    .await?;
    Ok(match containers_count(&data)? {
        0 => "Connected Successfully, but there are no containers?".into(),
        n => format!("Connected Successfully. Amount of containers: {n}"),
    })
}

fn containers_count(data: &Value) -> anyhow::Result<usize> {
    match data.as_array() {
        Some(a) if a.first().is_none_or(|c| c.get("ImageID").is_some()) => Ok(a.len()),
        _ => anyhow::bail!("Invalid Docker response, is it Docker really a daemon?"),
    }
}

/// Map `GET /containers/{id}/json` to a check result (upstream docker branch).
fn evaluate(data: &Value) -> anyhow::Result<CheckResult> {
    let state = data
        .get("State")
        .filter(|s| s.is_object())
        .ok_or_else(|| anyhow::anyhow!("Container state is not available"))?;
    let flag = |k: &str| state.get(k).and_then(Value::as_bool).unwrap_or(false);
    let status = state
        .get("Status")
        .map(crate::util::js_string)
        .unwrap_or_else(|| "undefined".into());
    if !flag("Running") {
        anyhow::bail!("Container State is {status}");
    }
    if flag("Paused") {
        anyhow::bail!("Container is in a paused state");
    }
    let pending = |msg: String| CheckResult {
        status: Status::Pending,
        msg,
        ..Default::default()
    };
    if flag("Restarting") {
        return Ok(pending(
            "Container is reporting it is currently restarting".into(),
        ));
    }
    match state.pointer("/Health/Status").and_then(Value::as_str) {
        Some("none") | None => Ok(CheckResult::up(
            format!(
                "Container has not reported health and is currently {status}. As it is running, it is considered UP. Consider adding a health check for better service visibility"
            ),
            None,
        )),
        Some("healthy") => Ok(CheckResult::up("healthy", None)),
        Some("unhealthy") => {
            anyhow::bail!("Container State is unhealthy according to its healthcheck")
        }
        Some(other) => Ok(pending(other.into())),
    }
}

#[async_trait]
impl MonitorType for Docker {
    fn id(&self) -> &'static str {
        "docker"
    }
    fn name(&self) -> &'static str {
        "Docker Container"
    }
    fn common(&self) -> &'static [&'static str] {
        &["docker_host"]
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::text("docker_container", "Container Name / ID").required()]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let host = ctx
            .docker_host
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Failed to load docker host config"))?;
        let container = cfg_str(&ctx.monitor, "docker_container");
        let start = std::time::Instant::now();
        let path = format!(
            "/containers/{}/json",
            url::form_urlencoded::byte_serialize(container.as_bytes()).collect::<String>()
        );
        let data = docker_get(host, &path, interval_deadline(&ctx.monitor), &ctx.data_dir).await?;
        let mut r = evaluate(&data)?;
        r.ping = Some(crate::util::elapsed_ms(start));
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn container_states() {
        let r = evaluate(&json!({"State": {"Running": true, "Status": "running"}})).unwrap();
        assert_eq!(r.status, Status::Up);
        assert!(
            r.msg
                .starts_with("Container has not reported health and is currently running.")
        );
        let r = evaluate(&json!({"State": {"Running": true, "Health": {"Status": "healthy"}}}))
            .unwrap();
        assert_eq!((r.status, r.msg.as_str()), (Status::Up, "healthy"));
        let r = evaluate(&json!({"State": {"Running": true, "Health": {"Status": "starting"}}}))
            .unwrap();
        assert_eq!((r.status, r.msg.as_str()), (Status::Pending, "starting"));
        let r = evaluate(&json!({"State": {"Running": true, "Restarting": true}})).unwrap();
        assert_eq!(r.status, Status::Pending);
        let e = |v| evaluate(&v).unwrap_err().to_string();
        assert_eq!(e(json!({})), "Container state is not available");
        assert_eq!(
            e(json!({"State": {"Running": false, "Status": "exited"}})),
            "Container State is exited"
        );
        assert_eq!(
            e(json!({"State": {"Running": true, "Paused": true}})),
            "Container is in a paused state"
        );
        assert_eq!(
            e(json!({"State": {"Running": true, "Health": {"Status": "unhealthy"}}})),
            "Container State is unhealthy according to its healthcheck"
        );
    }

    #[test]
    fn test_docker_host_responses() {
        assert_eq!(
            containers_count(&json!([{"ImageID": "a"}, {"ImageID": "b"}])).unwrap(),
            2
        );
        assert_eq!(containers_count(&json!([])).unwrap(), 0);
        assert!(containers_count(&json!({"message": "x"})).is_err());
        assert!(
            containers_count(&json!([{"Id": "a"}]))
                .unwrap_err()
                .to_string()
                .contains("is it Docker really a daemon")
        );
        assert_eq!(patch_docker_url("tcp://host:2375"), "http://host:2375");
    }

    #[tokio::test]
    async fn raw_http_parsing() {
        let (mut a, b) = tokio::io::duplex(4096);
        let srv = tokio::spawn(async move {
            let mut buf = [0u8; 256];
            let _ = a.read(&mut buf).await;
            a.write_all(b"HTTP/1.0 200 OK\r\nContent-Type: application/json\r\n\r\n[]")
                .await
                .unwrap();
        });
        let (status, body) = raw_get(b, "/containers/json").await.unwrap();
        srv.await.unwrap();
        assert_eq!((status, body.as_slice()), (200, b"[]".as_slice()));
    }
}
