//! Monitor type `gamedig`. Upstream: server/monitor-types/gamedig.js (node-gamedig); here rust-gamedig.
use std::net::IpAddr;
use std::time::{Duration, Instant};

use gamedig::games::query::query_with_timeout_and_extra_settings;
use gamedig::{GAMES, TimeoutSettings};
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{Field, FieldKind, SelectOption};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};

use crate::util::{cfg_str, elapsed_ms};

pub struct Gamedig;

async fn resolve(host: &str) -> anyhow::Result<IpAddr> {
    if let Ok(ip) = host.parse() {
        return Ok(ip);
    }
    tokio::net::lookup_host((host, 0))
        .await?
        .map(|a| a.ip())
        .next()
        .ok_or_else(|| anyhow::anyhow!("Failed to resolve hostname {host}"))
}

#[async_trait]
impl MonitorType for Gamedig {
    fn id(&self) -> &'static str {
        "gamedig"
    }
    fn name(&self) -> &'static str {
        "GameDig"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        let mut options: Vec<SelectOption> = GAMES
            .entries()
            .map(|(id, g)| SelectOption {
                value: (*id).into(),
                label: g.name.into(),
            })
            .collect();
        options.push(SelectOption {
            value: TERRARIA.into(),
            label: "Terraria".into(),
        });
        options.sort_by(|a, b| a.label.cmp(&b.label));
        vec![
            Field::new("game", "Game", FieldKind::Select { options }).required(),
            Field::password("gamedigToken", "Token").help(
                "Optional. Some game servers require an authentication token (Terraria: a TShock REST token).",
            ),
            Field::bool("gamedigGivenPortOnly", "Gamedig: Guess Port")
                .default_value(true)
                .help("The port used by Valve Server Query Protocol may be different from the client port. Try this if the monitor cannot connect to your server."),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let m = &ctx.monitor;
        let game_id = cfg_str(m, "game");
        if game_id == TERRARIA {
            return terraria(ctx).await;
        }
        let game = GAMES
            .get(game_id.as_str())
            .ok_or_else(|| anyhow::anyhow!("Unknown game '{game_id}'"))?;
        let host = m.hostname.clone().unwrap_or_default();
        let ip = resolve(&host).await?;
        let port = m
            .port
            .map(u16::try_from)
            .transpose()
            .map_err(|_| anyhow::anyhow!("Invalid port"))?;
        let given_port_only = m.config.get("gamedigGivenPortOnly").is_none()
            || crate::util::cfg_bool(m, "gamedigGivenPortOnly");
        // node-gamedig defaults: socketTimeout 2 s, one try per port, attemptTimeout 10 s.
        let t = Some(Duration::from_secs(2));
        let timeouts = TimeoutSettings::new(t, t, t, 0).map_err(|e| anyhow::anyhow!("{e}"))?;
        let extra = (host.parse::<IpAddr>().is_err())
            .then(|| game.request_settings.clone().set_hostname(host.clone()));
        let start = Instant::now();
        let mut last = anyhow::anyhow!("No port to query");
        for port in ports(port, game.default_port, given_port_only) {
            let extra = extra.clone();
            // rust-gamedig uses blocking sockets.
            let attempt = tokio::task::spawn_blocking(move || {
                query_with_timeout_and_extra_settings(game, &ip, Some(port), Some(timeouts), extra)
                    .map(|r| r.name().unwrap_or_default().to_string())
                    .map_err(|e| anyhow::anyhow!("{e}"))
            });
            match tokio::time::timeout(Duration::from_secs(10), attempt).await {
                Ok(Ok(Ok(name))) => return Ok(CheckResult::up(name, Some(elapsed_ms(start)))),
                Ok(Ok(Err(e))) => last = e,
                Ok(Err(e)) => last = e.into(),
                Err(_) => last = anyhow::anyhow!("Attempt timed out"),
            }
        }
        Err(last)
    }
}

/// node-gamedig's `terraria` protocol (TShock REST API), which rust-gamedig lacks.
const TERRARIA: &str = "terraria";

async fn terraria(ctx: &CheckContext) -> anyhow::Result<CheckResult> {
    let m = &ctx.monitor;
    let host = m.hostname.clone().unwrap_or_default();
    let host = if host.contains(':') {
        format!("[{host}]")
    } else {
        host
    };
    let given = m
        .port
        .map(u16::try_from)
        .transpose()
        .map_err(|_| anyhow::anyhow!("Invalid port"))?;
    let given_port_only = m.config.get("gamedigGivenPortOnly").is_none()
        || crate::util::cfg_bool(m, "gamedigGivenPortOnly");
    let token = cfg_str(m, "gamedigToken");
    let start = Instant::now();
    let mut last = anyhow::anyhow!("No port to query");
    // shortcut: tries TShock's default REST port 7878 rather than node-gamedig's game port + 101.
    for port in ports(given, 7878, given_port_only) {
        let json: anyhow::Result<serde_json::Value> = async {
            let mut url = url::Url::parse(&format!("http://{host}:{port}/v2/server/status"))?;
            url.query_pairs_mut().append_pair("players", "true");
            if !token.is_empty() {
                url.query_pairs_mut().append_pair("token", &token);
            }
            let res = ctx
                .http
                .get(url)
                .timeout(Duration::from_secs(10))
                .send()
                .await?
                .error_for_status()?;
            Ok(serde_json::from_str(&res.text().await?)?)
        }
        .await;
        match json {
            Ok(j) if j.get("status").and_then(serde_json::Value::as_str) == Some("200") => {
                let name = j
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default();
                return Ok(CheckResult::up(name.to_string(), Some(elapsed_ms(start))));
            }
            Ok(_) => last = anyhow::anyhow!("Invalid status"),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// Ports to try, in order. node-gamedig adds the game's query port (and port offsets) to the given
/// port unless "given port only" is set; rust-gamedig only knows each game's default query port.
fn ports(given: Option<u16>, default: u16, given_port_only: bool) -> Vec<u16> {
    match given {
        Some(p) if given_port_only || p == default => vec![p],
        Some(p) => vec![default, p],
        None => vec![default],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_list_is_populated() {
        let fields = Gamedig.fields();
        let FieldKind::Select { options } = &fields[0].kind else {
            panic!("game is a select")
        };
        assert!(
            options
                .iter()
                .any(|o| o.value == "minecraft" || o.value == "minecraftjava")
        );
    }

    #[test]
    fn port_attempts() {
        assert_eq!(ports(Some(25565), 27015, true), [25565]);
        assert_eq!(ports(Some(25565), 27015, false), [27015, 25565]);
        assert_eq!(ports(Some(27015), 27015, false), [27015]);
        assert_eq!(ports(None, 27015, true), [27015]);
    }

    fn ctx(config: serde_json::Value, port: i32) -> CheckContext {
        CheckContext {
            monitor: ruptime_plugin::ruptime_core::Monitor {
                kind: "gamedig".into(),
                hostname: Some("127.0.0.1".into()),
                port: Some(port),
                timeout: 48.0,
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
    async fn unreachable_server_rejects() {
        let ctx = ctx(serde_json::json!({"game": "teamfortress2"}), 1);
        // The monitor timeout (48 s by default) plays no part: sockets give up after 2 s.
        let start = Instant::now();
        assert!(Gamedig.check(&ctx).await.is_err());
        assert!(start.elapsed() < Duration::from_secs(8));
    }

    /// TShock REST: the token goes in the query string; the server name becomes the message.
    #[tokio::test]
    async fn terraria_sends_token() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let mut buf = vec![0; 2048];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_string();
                let body = if req.starts_with("GET /v2/server/status?players=true&token=s3cret ") {
                    r#"{"status":"200","name":"My World","port":7777,"playercount":0,"maxplayers":8,"players":[]}"#
                } else {
                    r#"{"status":"401","error":"Not authorized"}"#
                };
                let resp = format!(
                    "HTTP/1.1 200 OK
content-type: application/json
content-length: {}
connection: close

{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        let port = i32::from(port);
        let ok = Gamedig
            .check(&ctx(
                serde_json::json!({"game": "terraria", "gamedigToken": "s3cret"}),
                port,
            ))
            .await
            .unwrap();
        assert_eq!(ok.msg, "My World");
        let e = Gamedig
            .check(&ctx(
                serde_json::json!({"game": "terraria", "gamedigToken": "wrong"}),
                port,
            ))
            .await
            .unwrap_err();
        assert_eq!(e.to_string(), "Invalid status");
    }
}
