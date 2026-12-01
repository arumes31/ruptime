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
        vec![Field::new("game", "Game", FieldKind::Select { options }).required()]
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
        let t = Some(Duration::from_secs_f64(m.timeout.clamp(1.0, 60.0)));
        let timeouts = TimeoutSettings::new(t, t, t, 0).map_err(|e| anyhow::anyhow!("{e}"))?;
        let extra = (host.parse::<IpAddr>().is_err())
            .then(|| game.request_settings.clone().set_hostname(host.clone()));
        let start = Instant::now();
        // rust-gamedig uses blocking sockets.
        let name = tokio::task::spawn_blocking(move || {
            query_with_timeout_and_extra_settings(game, &ip, port, Some(timeouts), extra)
                .map(|r| r.name().unwrap_or_default().to_string())
                .map_err(|e| anyhow::anyhow!("{e}"))
        })
        .await??;
        Ok(CheckResult::up(name, Some(elapsed_ms(start))))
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

    #[tokio::test]
    async fn unreachable_server_rejects() {
        let mut config = ruptime_plugin::ruptime_core::JsonMap::new();
        config.insert("game".into(), "teamfortress2".into());
        let ctx = CheckContext {
            monitor: ruptime_plugin::ruptime_core::Monitor {
                kind: "gamedig".into(),
                hostname: Some("127.0.0.1".into()),
                port: Some(1),
                timeout: 1.0,
                config,
                ..Default::default()
            },
            http: reqwest::Client::new(),
            proxy: None,
            docker_host: None,
            remote_browser: None,
            children: vec![],
            child_names: vec![],
            settings: Default::default(),
            state: None,
            last_heartbeat: None,
            now: chrono::Utc::now(),
        };
        assert!(Gamedig.check(&ctx).await.is_err());
    }
}
