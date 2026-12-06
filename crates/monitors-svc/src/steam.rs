//! Monitor type `steam`. Upstream: server/monitor-types/steam.js.
use std::net::IpAddr;
use std::time::Duration;

use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use serde_json::Value;

pub struct Steam;

const STEAM_API_URL: &str = "https://api.steampowered.com/IGameServersService/GetServerList/v1/";

/// Upstream `resolveSteamHostname`: IPs pass through, hostnames resolve preferring IPv4.
fn pick_address(hostname: &str, resolved: &[IpAddr]) -> anyhow::Result<String> {
    resolved
        .iter()
        .find(|a| a.is_ipv4())
        .or_else(|| resolved.first())
        .map(ToString::to_string)
        .ok_or_else(|| anyhow::anyhow!("Unable to resolve Steam server hostname \"{hostname}\": DNS lookup returned no addresses"))
}

async fn build_server_filter(hostname: &str, port: i32) -> anyhow::Result<String> {
    let ip = if hostname.parse::<IpAddr>().is_ok() {
        hostname.to_string()
    } else {
        let addrs: Vec<IpAddr> = tokio::net::lookup_host((hostname, 0))
            .await
            .map_err(|e| {
                anyhow::anyhow!("Unable to resolve Steam server hostname \"{hostname}\": {e}")
            })?
            .map(|s| s.ip())
            .collect();
        pick_address(hostname, &addrs)?
    };
    Ok(format!("addr\\{ip}:{port}"))
}

/// Upstream `checkStatusCode`.
fn check_status_code(status: u16, accepted: &[String]) -> bool {
    accepted.iter().any(|range| {
        let parts: Vec<Option<u16>> = range.split('-').map(|s| s.trim().parse().ok()).collect();
        match parts.as_slice() {
            [Some(c)] => status == *c,
            [Some(lo), Some(hi)] => (*lo..=*hi).contains(&status),
            _ => false,
        }
    })
}

fn server_name(body: &Value) -> anyhow::Result<String> {
    match body.pointer("/response/servers/0") {
        Some(s) => Ok(s
            .get("name")
            .map(crate::util::js_string)
            .unwrap_or_else(|| "undefined".into())),
        None => anyhow::bail!("Server not found on Steam"),
    }
}

#[async_trait]
impl MonitorType for Steam {
    fn id(&self) -> &'static str {
        "steam"
    }
    fn name(&self) -> &'static str {
        "Steam Game Server"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let m = &ctx.monitor;
        let key = ctx
            .settings
            .get("steamAPIKey")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string();
        if key.is_empty() {
            anyhow::bail!("Steam API Key not found");
        }
        let filter = build_server_filter(
            m.hostname.as_deref().unwrap_or_default(),
            m.port.unwrap_or_default(),
        )
        .await?;
        let res = ctx
            .http
            .get(url::Url::parse_with_params(
                STEAM_API_URL,
                [("filter", filter.as_str()), ("key", key.as_str())],
            )?)
            .header("Accept", "*/*")
            .timeout(Duration::from_secs_f64(m.timeout.max(1.0)))
            .send()
            .await
            .map_err(|e| anyhow::anyhow!("{}", e.without_url()))?;
        let status = res.status().as_u16();
        if !check_status_code(status, &m.accepted_statuscodes) {
            anyhow::bail!("Request failed with status code {status}");
        }
        let body: Value = res
            .json()
            .await
            .map_err(|e| anyhow::anyhow!("{}", e.without_url()))?;
        let name = server_name(&body)?;
        // ICMP ping of the game server; like upstream, a failed ping leaves the value unset.
        let ping = crate::util::system_ping(m.hostname.as_deref().unwrap_or_default())
            .await
            .ok();
        Ok(CheckResult::up(name, ping))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn ips_skip_dns() {
        assert_eq!(
            build_server_filter("192.0.2.10", 27015).await.unwrap(),
            "addr\\192.0.2.10:27015"
        );
        assert_eq!(
            build_server_filter("2001:db8::10", 1).await.unwrap(),
            "addr\\2001:db8::10:1"
        );
    }

    #[test]
    fn prefers_ipv4() {
        let addrs: Vec<IpAddr> = vec![
            "2001:db8::20".parse().unwrap(),
            "203.0.113.20".parse().unwrap(),
        ];
        assert_eq!(pick_address("h", &addrs).unwrap(), "203.0.113.20");
        assert!(
            pick_address("h", &[])
                .unwrap_err()
                .to_string()
                .contains("DNS lookup returned no addresses")
        );
    }

    #[test]
    fn status_codes_and_body() {
        let acc = vec!["200-299".to_string(), "418".to_string()];
        assert!(
            check_status_code(204, &acc)
                && check_status_code(418, &acc)
                && !check_status_code(404, &acc)
        );
        assert_eq!(
            server_name(&json!({"response": {"servers": [{"name": "Test Steam Server"}]}}))
                .unwrap(),
            "Test Steam Server"
        );
        assert_eq!(
            server_name(&json!({"response": {}}))
                .unwrap_err()
                .to_string(),
            "Server not found on Steam"
        );
    }
}
