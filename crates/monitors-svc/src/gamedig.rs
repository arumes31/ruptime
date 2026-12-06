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
        options.sort_by(|a, b| a.label.cmp(&b.label));
        vec![
            Field::new("game", "Game", FieldKind::Select { options }).required(),
            Field::password("gamedigToken", "Token").help(
                "Optional. Some game servers require an authentication token. None of the query protocols built into ruptime takes one yet, so it is stored but not sent.",
            ),
            Field::bool("gamedigGivenPortOnly", "Gamedig: Guess Port")
                .default_value(true)
                .help("The port used by Valve Server Query Protocol may be different from the client port. Try this if the monitor cannot connect to your server."),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let m = &ctx.monitor;
        let game_id = cfg_str(m, "game");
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

    #[tokio::test]
    async fn unreachable_server_rejects() {
        let mut config = ruptime_plugin::ruptime_core::JsonMap::new();
        config.insert("game".into(), "teamfortress2".into());
        let ctx = CheckContext {
            monitor: ruptime_plugin::ruptime_core::Monitor {
                kind: "gamedig".into(),
                hostname: Some("127.0.0.1".into()),
                port: Some(1),
                timeout: 48.0,
                config,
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
        };
        // The monitor timeout (48 s by default) plays no part: sockets give up after 2 s.
        let start = Instant::now();
        assert!(Gamedig.check(&ctx).await.is_err());
        assert!(start.elapsed() < Duration::from_secs(8));
    }
}
