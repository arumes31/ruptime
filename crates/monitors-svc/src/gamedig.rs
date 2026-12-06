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
        options.extend(EXTRA_GAMES.iter().map(|(id, name)| SelectOption {
            value: (*id).into(),
            label: (*name).into(),
        }));
        options.sort_by(|a, b| a.label.cmp(&b.label));
        vec![
            Field::new("game", "Game", FieldKind::Select { options }).required(),
            Field::password("gamedigToken", "Token").help(
                "Optional. Some game servers require an authentication token (Terraria: a TShock REST token; Hawakening: a client access token, with the server GUID as hostname; Farming Simulator: the stats feed code from settings.html; Satisfactory: an API token).",
            ),
            Field::bool("gamedigGivenPortOnly", "Gamedig: Guess Port")
                .default_value(true)
                .help("The port used by Valve Server Query Protocol may be different from the client port. Try this if the monitor cannot connect to your server."),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let m = &ctx.monitor;
        let game_id = cfg_str(m, "game");
        match game_id.as_str() {
            TERRARIA => return terraria(ctx).await,
            HAWAKENING => return hawakening(ctx, HAWAKENING_API).await,
            "farmingsimulator19" | "farmingsimulator22" | "farmingsimulator25" => {
                return farming_simulator(ctx).await;
            }
            SATISFACTORY => return satisfactory(ctx).await,
            _ => {}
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

/// node-gamedig games whose protocols rust-gamedig lacks (all take the token), ported below.
const EXTRA_GAMES: [(&str, &str); 6] = [
    (TERRARIA, "Terraria"),
    (HAWAKENING, "Hawakening"),
    ("farmingsimulator19", "Farming Simulator 19"),
    ("farmingsimulator22", "Farming Simulator 22"),
    ("farmingsimulator25", "Farming Simulator 25"),
    (SATISFACTORY, "Satisfactory"),
];

fn host_port(ctx: &CheckContext, default: u16) -> anyhow::Result<(String, u16)> {
    let m = &ctx.monitor;
    let port = match m.port {
        Some(p) if p != 0 => u16::try_from(p).map_err(|_| anyhow::anyhow!("Invalid port"))?,
        _ => default,
    };
    Ok((m.hostname.clone().unwrap_or_default(), port))
}

/// node-gamedig's `farmingsimulator` protocol: the dedicated server's XML stats feed, token as `code=`.
async fn farming_simulator(ctx: &CheckContext) -> anyhow::Result<CheckResult> {
    let (host, port) = host_port(ctx, 8080)?;
    let token = cfg_str(&ctx.monitor, "gamedigToken");
    if token.is_empty() {
        anyhow::bail!("No token provided. You can get it from http://{host}:{port}/settings.html");
    }
    let start = Instant::now();
    let mut url = url::Url::parse(&format!(
        "http://{}:{port}/feed/dedicated-server-stats.xml",
        url_host(&host)
    ))?;
    url.query_pairs_mut().append_pair("code", &token);
    let xml = ctx
        .http
        .get(url)
        .timeout(Duration::from_secs(10))
        .send()
        .await?
        .error_for_status()?
        .text()
        .await?;
    let name = xml_attr(&xml, "Server", "name")
        .ok_or_else(|| anyhow::anyhow!("Invalid XML received from Farming Simulator Server"))?;
    Ok(CheckResult::up(name, Some(elapsed_ms(start))))
}

fn url_host(host: &str) -> String {
    if host.contains(':') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}

/// Attribute `attr` of the first `<tag ...>` element, entities decoded (empty when the tag lacks it).
/// shortcut: a scan of the start tag, not a validating XML parse like node-gamedig's fast-xml-parser.
fn xml_attr(xml: &str, tag: &str, attr: &str) -> Option<String> {
    let open = format!("<{tag}");
    let start = xml
        .match_indices(&open)
        .map(|(i, _)| i + open.len())
        .find(|&i| {
            xml[i..]
                .chars()
                .next()
                .is_some_and(|c| c.is_whitespace() || c == '>' || c == '/')
        })?;
    let mut rest = &xml[start..start + xml[start..].find('>')?];
    while let Some(eq) = rest.find('=') {
        let key = rest[..eq].trim();
        let after = rest[eq + 1..].trim_start();
        let quote = after.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let end = after[1..].find(quote)?;
        if key == attr {
            return Some(
                after[1..=end]
                    .replace("&lt;", "<")
                    .replace("&gt;", ">")
                    .replace("&quot;", "\"")
                    .replace("&apos;", "'")
                    .replace("&amp;", "&"),
            );
        }
        rest = &after[end + 2..];
    }
    Some(String::new())
}

/// node-gamedig's `satisfactory` protocol: the UDP lightweight query gives the name; then the HTTPS API
/// (`QueryServerState` with `Authorization: Bearer <token>`, a passwordless-login token without one) is
/// asked for player counts, and its failure is ignored, as in node-gamedig.
const SATISFACTORY: &str = "satisfactory";

async fn satisfactory(ctx: &CheckContext) -> anyhow::Result<CheckResult> {
    let (host, port) = host_port(ctx, 7777)?;
    let ip = resolve(&host).await?;
    let start = Instant::now();
    let sock =
        tokio::net::UdpSocket::bind(if ip.is_ipv4() { "0.0.0.0:0" } else { "[::]:0" }).await?;
    sock.connect((ip, port)).await?;
    sock.send(&[0xD5, 0xF6, 0, 1, 5, 5, 5, 5, 5, 5, 5, 5, 1])
        .await?;
    let mut buf = [0u8; 2048];
    // node-gamedig's socketTimeout
    let name = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let n = sock.recv(&mut buf).await?;
            if buf.get(..4) == Some(&[0xD5, 0xF6, 1, 2]) {
                continue; // node-gamedig skips these packets
            }
            break satisfactory_name(&buf[..n]);
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("Timeout"))??;
    let token = cfg_str(&ctx.monitor, "gamedigToken");
    let api = format!("https://{}:{port}/api/v1/", url_host(&host));
    if let Err(e) = satisfactory_api(&api, &token).await {
        tracing::debug!("Satisfactory HTTP API query failed: {e}");
    }
    Ok(CheckResult::up(name, Some(elapsed_ms(start))))
}

/// Server name of a lightweight-query response: header 4, cookie 8, state 1, version 4, flags 8,
/// sub-state count 1 (+3 each), name length u16 LE, name.
fn satisfactory_name(p: &[u8]) -> anyhow::Result<String> {
    let bad = || anyhow::anyhow!("Invalid Satisfactory response");
    let count = usize::from(*p.get(25).ok_or_else(bad)?);
    let at = 26 + count * 3;
    let len = usize::from(u16::from_le_bytes(
        p.get(at..at + 2)
            .ok_or_else(bad)?
            .try_into()
            .map_err(|_| bad())?,
    ));
    let name = p.get(at + 2..at + 2 + len).ok_or_else(bad)?;
    Ok(String::from_utf8_lossy(name).into_owned())
}

async fn satisfactory_api(url: &str, token: &str) -> anyhow::Result<serde_json::Value> {
    // Satisfactory servers use self-signed certificates unless set up otherwise (node-gamedig's default).
    let http = reqwest::Client::builder()
        .danger_accept_invalid_certs(true)
        .timeout(Duration::from_secs(10))
        .build()?;
    let call = |body: serde_json::Value, bearer: Option<String>| {
        let mut req = http
            .post(url)
            .header("Content-Type", "application/json")
            .body(body.to_string());
        if let Some(t) = bearer {
            req = req.header("Authorization", format!("Bearer {t}"));
        }
        async move {
            let v: serde_json::Value =
                serde_json::from_str(&req.send().await?.error_for_status()?.text().await?)?;
            v.get("data")
                .filter(|d| !d.is_null())
                .cloned()
                .ok_or_else(|| anyhow::anyhow!("Unable to retrieve data from server"))
        }
    };
    let token = if token.is_empty() {
        let login = serde_json::json!({"function": "PasswordlessLogin", "data": {"MinimumPrivilegeLevel": "Client"}});
        call(login, None).await?["authenticationToken"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    } else {
        token.to_string()
    };
    call(
        serde_json::json!({"function": "QueryServerState"}),
        Some(token),
    )
    .await
}

/// node-gamedig's `hawakening` protocol (Meteor master server of hawakening.com), which rust-gamedig lacks.
const HAWAKENING: &str = "hawakening";
const HAWAKENING_API: &str = "https://hawakening.com/api";

/// One Meteor backend call; the access token goes in `Authorization: Basic <token>` as node-gamedig sends it.
async fn meteor(
    ctx: &CheckContext,
    api: &str,
    endpoint: &str,
    token: Option<&str>,
) -> anyhow::Result<serde_json::Value> {
    let mut req = ctx
        .http
        .get(format!("{api}/{endpoint}"))
        .header("Accept", "*/*")
        .header("Content-Type", "application/json")
        .timeout(Duration::from_secs(10));
    if let Some(t) = token {
        req = req.header("Authorization", format!("Basic {t}"));
    }
    let res = req.send().await?.error_for_status()?;
    Ok(serde_json::from_str(&res.text().await?)?)
}

/// node-gamedig's `AssertResponseStatus`, `AssertResponseMessage` (expected) and, with `data`, `AssertResponseData`.
fn meteor_assert(
    r: &serde_json::Value,
    tag: &str,
    expected: &str,
    data: bool,
) -> anyhow::Result<()> {
    if r.get("Status").and_then(serde_json::Value::as_i64) != Some(200) {
        anyhow::bail!("Error retrieving {tag} with no valid response.");
    }
    let message = r.get("Message").and_then(serde_json::Value::as_str);
    if message.map(str::to_lowercase) != Some(expected.to_lowercase()) {
        anyhow::bail!(
            "Invalid {tag} message received. Response message: {}",
            message.unwrap_or("undefined")
        );
    }
    if data && !r.get("Result").is_some_and(crate::util::js_truthy) {
        anyhow::bail!("No {tag} received");
    }
    Ok(())
}

/// shortcut: with only a token (all upstream passes) node-gamedig would look up `users/undefined` and a
/// `serverId` upstream never sets, so it could not succeed; here the hostname is the server GUID and the
/// user, match-info, exit and logout calls are skipped. Up means: listed by the master server.
async fn hawakening(ctx: &CheckContext, api: &str) -> anyhow::Result<CheckResult> {
    let m = &ctx.monitor;
    let token = cfg_str(m, "gamedigToken");
    if token.is_empty() {
        anyhow::bail!("No user name or password");
    }
    let server_id = m.hostname.clone().unwrap_or_default();
    let start = Instant::now();
    // retrieveClientAccessToken -> checkAccess
    let r = meteor(ctx, api, "status/services", None).await?;
    meteor_assert(&r, "service status", "Status found", false)?;
    let r = meteor(ctx, api, "bundles", Some(&token)).await?;
    meteor_assert(&r, "bundles", "Bundles Filter successful", false)?;
    // getMasterServerList
    let r = meteor(ctx, api, "gameServerListings", Some(&token)).await?;
    meteor_assert(&r, "server list", "Listings found", true)?;
    let servers = r
        .get("Result")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| {
            anyhow::anyhow!("Invalid data received from master server. Expecting list of data")
        })?;
    if servers.is_empty() {
        anyhow::bail!("No data received from master server.");
    }
    let listing = servers
        .iter()
        .find(|s| s.get("Guid").and_then(serde_json::Value::as_str) == Some(server_id.as_str()))
        .ok_or_else(|| anyhow::anyhow!("Server not found in master server listing"))?;
    let name = listing
        .get("ServerName")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    Ok(CheckResult::up(name.to_string(), Some(elapsed_ms(start))))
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

    /// Meteor master server mock: the token must arrive as `Basic <token>` on authenticated calls.
    #[tokio::test]
    async fn hawakening_lists_server() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let api = format!("http://{}/api", l.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let mut buf = vec![0; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).to_lowercase();
                let path = req.split(' ').nth(1).unwrap_or_default().to_string();
                let authed = req.contains("authorization: basic tok");
                let body = match path.as_str() {
                    "/api/status/services" => r#"{"Status":200,"Message":"Status found"}"#,
                    "/api/bundles" if authed => {
                        r#"{"Status":200,"Message":"Bundles Filter Successful"}"#
                    }
                    "/api/gameserverlistings" if authed => {
                        r#"{"Status":200,"Message":"Listings found","Result":[{"Guid":"a-1","ServerName":"Arena","Users":[],"MaxUsers":8}]}"#
                    }
                    _ => r#"{"Status":401,"Message":"Unauthorized"}"#,
                };
                let resp = format!(
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        let run = |host: &str, token: &str| {
            let mut c = ctx(
                serde_json::json!({"game": "hawakening", "gamedigToken": token}),
                7777,
            );
            c.monitor.hostname = Some(host.into());
            c
        };
        let ok = hawakening(&run("a-1", "tok"), &api).await.unwrap();
        assert_eq!(ok.msg, "Arena");
        let e = hawakening(&run("b-2", "tok"), &api).await.unwrap_err();
        assert_eq!(e.to_string(), "Server not found in master server listing");
        let e = hawakening(&run("a-1", "bad"), &api).await.unwrap_err();
        assert_eq!(
            e.to_string(),
            "Error retrieving bundles with no valid response."
        );
        let e = hawakening(&run("a-1", ""), &api).await.unwrap_err();
        assert_eq!(e.to_string(), "No user name or password");
    }

    /// One-shot HTTP mock: answers every request with `reply(request)` as JSON or XML.
    async fn http_mock(reply: fn(&str) -> String) -> u16 {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let mut buf = vec![0; 4096];
                let n = s.read(&mut buf).await.unwrap_or(0);
                let body = reply(&String::from_utf8_lossy(&buf[..n]));
                let resp = format!(
                    "HTTP/1.1 200 OK
content-length: {}
connection: close

{body}",
                    body.len()
                );
                let _ = s.write_all(resp.as_bytes()).await;
            }
        });
        port
    }

    #[test]
    fn xml_attributes() {
        let xml = r#"<?xml version="1.0"?><Server game="FS" name='Tom &amp; Jerry' mapName="Elmcreek"><Slots/></Server>"#;
        assert_eq!(
            xml_attr(xml, "Server", "name").as_deref(),
            Some("Tom & Jerry")
        );
        assert_eq!(xml_attr(xml, "Server", "missing").as_deref(), Some(""));
        assert_eq!(xml_attr("<html></html>", "Server", "name"), None);
        assert_eq!(xml_attr("<Servers name=\"x\"/>", "Server", "name"), None);
    }

    #[tokio::test]
    async fn farming_simulator_sends_code() {
        let port = http_mock(|req| {
            if req.starts_with("GET /feed/dedicated-server-stats.xml?code=abc ") {
                r#"<Server name="My Farm" mapName="Elmcreek"><Slots capacity="16" numUsed="0"/></Server>"#.into()
            } else {
                "<html>forbidden</html>".into()
            }
        })
        .await;
        let run = |token: &str| {
            ctx(
                serde_json::json!({"game": "farmingsimulator22", "gamedigToken": token}),
                i32::from(port),
            )
        };
        assert_eq!(Gamedig.check(&run("abc")).await.unwrap().msg, "My Farm");
        assert_eq!(
            Gamedig.check(&run("nope")).await.unwrap_err().to_string(),
            "Invalid XML received from Farming Simulator Server"
        );
        assert_eq!(
            Gamedig.check(&run("")).await.unwrap_err().to_string(),
            format!("No token provided. You can get it from http://127.0.0.1:{port}/settings.html")
        );
    }

    #[tokio::test]
    async fn satisfactory_udp_query() {
        let sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = sock.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut buf = [0u8; 64];
            while let Ok((n, from)) = sock.recv_from(&mut buf).await {
                if buf[..n] != [0xD5, 0xF6, 0, 1, 5, 5, 5, 5, 5, 5, 5, 5, 1] {
                    continue;
                }
                let mut p = vec![0xD5, 0xF6, 1, 1];
                p.extend([5u8; 8]); // cookie
                p.push(3); // state
                p.extend(400_000u32.to_le_bytes());
                p.extend([0u8; 8]); // flags
                p.push(1); // one sub state
                p.extend([0u8; 3]);
                p.extend(7u16.to_le_bytes());
                p.extend(b"Factory");
                let _ = sock.send_to(&p, from).await;
            }
        });
        // no HTTPS API on the port: ignored as in node-gamedig
        let ok = Gamedig
            .check(&ctx(
                serde_json::json!({"game": "satisfactory", "gamedigToken": "t"}),
                i32::from(port),
            ))
            .await
            .unwrap();
        assert_eq!(ok.msg, "Factory");
        assert!(satisfactory_name(&[0xD5, 0xF6, 1, 1]).is_err());
    }

    /// The API half over plain HTTP: the token goes in `Authorization: Bearer`; without one a
    /// passwordless-login token is fetched first.
    #[tokio::test]
    async fn satisfactory_api_bearer() {
        let port = http_mock(|req| {
            let req = req.to_lowercase();
            if req.contains("passwordlesslogin") {
                r#"{"data":{"authenticationToken":"anon"}}"#.into()
            } else if req.contains("authorization: bearer t0k")
                || req.contains("authorization: bearer anon")
            {
                r#"{"data":{"serverGameState":{"numConnectedPlayers":1,"playerLimit":4}}}"#.into()
            } else {
                r#"{"errorCode":"invalid_token"}"#.into()
            }
        })
        .await;
        let url = format!("http://127.0.0.1:{port}/api/v1/");
        let state = satisfactory_api(&url, "t0k").await.unwrap();
        assert_eq!(state["serverGameState"]["playerLimit"], 4);
        assert!(satisfactory_api(&url, "").await.is_ok());
        assert_eq!(
            satisfactory_api(&url, "bad").await.unwrap_err().to_string(),
            "Unable to retrieve data from server"
        );
    }
}
