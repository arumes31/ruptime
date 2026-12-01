//! One monitor check cycle (upstream `Monitor.start()` / `beat()`), driven by `crate::run`.
use std::time::Duration as StdDuration;

use chrono::{DateTime, Utc};
use kuma_core::{DockerHost, Heartbeat, LiveEvent, Monitor, MonitorTag, Notification, Proxy, RemoteBrowser, Status};
use kuma_plugin::{CheckContext, CheckResult, NotifyContext};
use kuma_state::AppState;
use serde_json::Value;
use sqlx::{PgPool, Row};

/// State carried between beats of one monitor task.
#[derive(Debug, Default)]
pub struct LoopState {
    pub prev: Option<Heartbeat>,
    pub retries: i32,
    last_prune_hour: Option<i64>,
}

/// Upstream `Monitor.isImportantBeat`.
pub fn is_important_beat(first: bool, prev: Option<Status>, cur: Status) -> bool {
    use Status::{Down, Maintenance, Pending, Up};
    first
        || matches!(
            (prev, cur),
            (Some(Down), Maintenance)
                | (Some(Up), Maintenance)
                | (Some(Maintenance), Down)
                | (Some(Maintenance), Up)
                | (Some(Up), Down)
                | (Some(Down), Up)
                | (Some(Pending), Down)
        )
}

/// Upstream `Monitor.isImportantForNotification`.
pub fn is_important_for_notification(first: bool, prev: Option<Status>, cur: Status) -> bool {
    use Status::{Down, Maintenance, Pending, Up};
    first || matches!((prev, cur), (Some(Maintenance), Down) | (Some(Up), Down) | (Some(Down), Up) | (Some(Pending), Down))
}

/// Upstream `flipStatus`.
fn flip(s: Status) -> Status {
    match s {
        Status::Up => Status::Down,
        Status::Down => Status::Up,
        other => other,
    }
}

fn json_strings(v: Value) -> Vec<String> {
    serde_json::from_value(v).unwrap_or_default()
}

pub(crate) async fn load_monitor(db: &PgPool, id: i64) -> anyhow::Result<Option<Monitor>> {
    let Some(r) = sqlx::query("SELECT * FROM monitors WHERE id = $1").bind(id).fetch_optional(db).await? else {
        return Ok(None);
    };
    let config: Value = r.try_get("config")?;
    let notification_ids = sqlx::query_scalar("SELECT notification_id FROM monitor_notifications WHERE monitor_id = $1 ORDER BY notification_id")
        .bind(id)
        .fetch_all(db)
        .await?;
    let tags = sqlx::query("SELECT mt.id, mt.tag_id, mt.value, t.name, t.color FROM monitor_tags mt JOIN tags t ON t.id = mt.tag_id WHERE mt.monitor_id = $1 ORDER BY mt.id")
        .bind(id)
        .fetch_all(db)
        .await?
        .iter()
        .map(|t| {
            Ok(MonitorTag {
                id: t.try_get("id")?,
                monitor_id: id,
                tag_id: t.try_get("tag_id")?,
                name: t.try_get("name")?,
                color: t.try_get("color")?,
                value: t.try_get("value")?,
            })
        })
        .collect::<sqlx::Result<Vec<_>>>()?;
    Ok(Some(Monitor {
        id,
        parent_id: r.try_get("parent_id")?,
        name: r.try_get("name")?,
        description: r.try_get("description")?,
        kind: r.try_get("type")?,
        active: r.try_get("active")?,
        interval: r.try_get("interval")?,
        retry_interval: r.try_get("retry_interval")?,
        resend_interval: r.try_get("resend_interval")?,
        max_retries: r.try_get("max_retries")?,
        timeout: r.try_get("timeout")?,
        upside_down: r.try_get("upside_down")?,
        url: r.try_get("url")?,
        hostname: r.try_get("hostname")?,
        port: r.try_get("port")?,
        weight: r.try_get("weight")?,
        proxy_id: r.try_get("proxy_id")?,
        docker_host_id: r.try_get("docker_host_id")?,
        remote_browser_id: r.try_get("remote_browser_id")?,
        push_token: r.try_get("push_token")?,
        accepted_statuscodes: json_strings(r.try_get("accepted_statuscodes")?),
        ignore_tls: r.try_get("ignore_tls")?,
        expiry_notification: r.try_get("expiry_notification")?,
        conditions: r.try_get("conditions")?,
        config: match config {
            Value::Object(map) => map,
            _ => Default::default(),
        },
        notification_ids,
        tags,
        created_at: r.try_get("created_at")?,
    }))
}

/// Upstream `isActive`: the monitor and every ancestor are active.
pub(crate) async fn is_active(db: &PgPool, id: i64) -> anyhow::Result<bool> {
    let inactive: Option<i64> = sqlx::query_scalar(
        "WITH RECURSIVE chain(id, parent_id, active, depth) AS (
             SELECT id, parent_id, active, 0 FROM monitors WHERE id = $1
             UNION ALL
             SELECT m.id, m.parent_id, m.active, c.depth + 1 FROM monitors m JOIN chain c ON m.id = c.parent_id WHERE c.depth < 100
         ) SELECT id FROM chain WHERE NOT active LIMIT 1",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    let exists: Option<i64> = sqlx::query_scalar("SELECT id FROM monitors WHERE id = $1").bind(id).fetch_optional(db).await?;
    Ok(exists.is_some() && inactive.is_none())
}

fn row_heartbeat(r: &sqlx::postgres::PgRow) -> anyhow::Result<Heartbeat> {
    Ok(Heartbeat {
        id: r.try_get("id")?,
        monitor_id: r.try_get("monitor_id")?,
        status: Status::try_from(r.try_get::<i16, _>("status")?).map_err(anyhow::Error::msg)?,
        msg: r.try_get("msg")?,
        time: r.try_get("time")?,
        ping: r.try_get("ping")?,
        duration: r.try_get("duration")?,
        important: r.try_get("important")?,
        retries: r.try_get("retries")?,
        down_count: r.try_get("down_count")?,
    })
}

async fn latest_heartbeat(db: &PgPool, monitor_id: i64) -> anyhow::Result<Option<Heartbeat>> {
    let row = sqlx::query("SELECT * FROM heartbeats WHERE monitor_id = $1 ORDER BY id DESC LIMIT 1")
        .bind(monitor_id)
        .fetch_optional(db)
        .await?;
    row.as_ref().map(row_heartbeat).transpose()
}

/// Notifications attached to the monitor (active ones only).
pub(crate) async fn notification_list(db: &PgPool, monitor_id: i64) -> anyhow::Result<Vec<Notification>> {
    let rows = sqlx::query(
        "SELECT n.id, n.name, n.provider, n.config, n.active, n.is_default FROM notifications n
         JOIN monitor_notifications mn ON mn.notification_id = n.id WHERE mn.monitor_id = $1 AND n.active ORDER BY n.id",
    )
    .bind(monitor_id)
    .fetch_all(db)
    .await?;
    rows.iter()
        .map(|r| {
            Ok(Notification {
                id: r.try_get("id")?,
                name: r.try_get("name")?,
                provider: r.try_get("provider")?,
                config: match r.try_get::<Value, _>("config")? {
                    Value::Object(m) => m,
                    _ => Default::default(),
                },
                active: r.try_get("active")?,
                is_default: r.try_get("is_default")?,
                apply_existing: false,
            })
        })
        .collect()
}

/// Latest status of each active direct child (no beat yet -> PENDING, as upstream's group type).
async fn children_statuses(db: &PgPool, monitor_id: i64) -> anyhow::Result<Vec<Status>> {
    let rows: Vec<Option<i16>> = sqlx::query_scalar(
        "SELECT (SELECT h.status FROM heartbeats h WHERE h.monitor_id = m.id ORDER BY h.id DESC LIMIT 1)
         FROM monitors m WHERE m.parent_id = $1 AND m.active ORDER BY m.id",
    )
    .bind(monitor_id)
    .fetch_all(db)
    .await?;
    Ok(rows.into_iter().map(|s| s.and_then(|s| Status::try_from(s).ok()).unwrap_or(Status::Pending)).collect())
}

async fn load_proxy(db: &PgPool, id: i64) -> anyhow::Result<Option<Proxy>> {
    let row = sqlx::query("SELECT id, protocol, host, port, auth, username, password, is_default FROM proxies WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await?;
    row.map(|r| {
        Ok(Proxy {
            id: r.try_get("id")?,
            protocol: r.try_get("protocol")?,
            host: r.try_get("host")?,
            port: r.try_get("port")?,
            auth: r.try_get("auth")?,
            username: r.try_get("username")?,
            password: r.try_get("password")?,
            is_default: r.try_get("is_default")?,
            apply_existing: false,
        })
    })
    .transpose()
}

async fn load_docker_host(db: &PgPool, id: i64) -> anyhow::Result<Option<DockerHost>> {
    let row = sqlx::query("SELECT id, name, docker_type, docker_daemon FROM docker_hosts WHERE id = $1").bind(id).fetch_optional(db).await?;
    row.map(|r| {
        Ok(DockerHost { id: r.try_get("id")?, name: r.try_get("name")?, docker_type: r.try_get("docker_type")?, docker_daemon: r.try_get("docker_daemon")? })
    })
    .transpose()
}

async fn load_remote_browser(db: &PgPool, id: i64) -> anyhow::Result<Option<RemoteBrowser>> {
    let row = sqlx::query("SELECT id, name, url FROM remote_browsers WHERE id = $1").bind(id).fetch_optional(db).await?;
    row.map(|r| Ok(RemoteBrowser { id: r.try_get("id")?, name: r.try_get("name")?, url: r.try_get("url")? })).transpose()
}

/// Per-monitor HTTP client: proxy, `ignore_tls`, timeout and the user agent.
pub(crate) fn http_client(monitor: &Monitor, proxy: Option<&Proxy>) -> anyhow::Result<reqwest::Client> {
    let mut b = reqwest::Client::builder()
        .user_agent(concat!("ruptime/", env!("CARGO_PKG_VERSION")))
        .timeout(StdDuration::from_secs_f64(monitor.timeout.max(0.001)))
        .tls_danger_accept_invalid_certs(monitor.ignore_tls);
    if let Some(p) = proxy {
        let scheme = if p.protocol == "socks" { "socks5" } else { p.protocol.as_str() };
        let mut url = url::Url::parse(&format!("{scheme}://{}:{}", p.host, p.port))?;
        if p.auth {
            url.set_username(p.username.as_deref().unwrap_or_default()).map_err(|()| anyhow::anyhow!("invalid proxy username"))?;
            url.set_password(p.password.as_deref()).map_err(|()| anyhow::anyhow!("invalid proxy password"))?;
        }
        b = b.proxy(reqwest::Proxy::all(url.as_str())?);
    }
    Ok(b.build()?)
}

async fn setting_string(db: &PgPool, key: &str) -> Option<String> {
    match kuma_state::get_setting(db, key).await {
        Ok(Some(Value::String(s))) if !s.is_empty() => Some(s),
        _ => None,
    }
}

/// Upstream `Monitor.sendNotification`.
async fn send_notification(state: &AppState, first: bool, monitor: &Monitor, beat: &Heartbeat) {
    if first && beat.status != Status::Down {
        return;
    }
    let text = if beat.status == Status::Up { "✅ Up" } else { "🔴 Down" };
    let msg = format!("[{}] [{text}] {}", monitor.name, beat.msg);
    let mut hb = beat.clone();
    if hb.msg.is_empty() {
        hb.msg = "N/A".into();
    }
    let list = match notification_list(&state.db, monitor.id).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!("monitor {}: cannot load notifications: {e:#}", monitor.id);
            return;
        }
    };
    let base_url = setting_string(&state.db, "primaryBaseURL").await;
    for n in &list {
        let ctx = NotifyContext {
            msg: msg.clone(),
            monitor: Some(monitor.clone()),
            heartbeat: Some(hb.clone()),
            http: state.http.clone(),
            base_url: base_url.clone(),
        };
        if let Err(e) = crate::notify::send(state, n, ctx).await {
            tracing::error!("Cannot send notification to {}: {e:#}", n.name);
        }
    }
}

/// Run the type's check, then monitor conditions. `Err` = DOWN with that message.
async fn run_check(state: &AppState, monitor: &Monitor, prev: Option<&Heartbeat>, now: DateTime<Utc>) -> Result<CheckResult, String> {
    let ty = state.monitors.get(&monitor.kind).ok_or_else(|| "Unknown Monitor Type".to_string())?;
    let db = &state.db;
    let err = |e: anyhow::Error| format!("{e:#}");
    let proxy = match monitor.proxy_id {
        Some(id) => load_proxy(db, id).await.map_err(err)?,
        None => None,
    };
    let ctx = CheckContext {
        http: http_client(monitor, proxy.as_ref()).map_err(err)?,
        proxy,
        docker_host: match monitor.docker_host_id {
            Some(id) => load_docker_host(db, id).await.map_err(err)?,
            None => None,
        },
        remote_browser: match monitor.remote_browser_id {
            Some(id) => load_remote_browser(db, id).await.map_err(err)?,
            None => None,
        },
        children: if monitor.kind == "group" { children_statuses(db, monitor.id).await.map_err(err)? } else { vec![] },
        last_heartbeat: prev.cloned(),
        now,
        monitor: monitor.clone(),
    };
    let started = std::time::Instant::now();
    // Guard against checks that ignore their own timeout.
    let guard = StdDuration::from_secs_f64(monitor.timeout * 2.0 + 1.0);
    let mut result = match tokio::time::timeout(guard, ty.check(&ctx)).await {
        Err(_) => return Err(format!("timeout by AbortSignal ({}s)", monitor.timeout)),
        Ok(r) => r.map_err(err)?,
    };
    if result.ping.is_none() {
        result.ping = Some(started.elapsed().as_secs_f64() * 1000.0);
    }
    if ty.supports_conditions() && monitor.conditions.as_array().is_some_and(|c| !c.is_empty()) {
        match crate::conditions::evaluate(&monitor.conditions, &result.vars) {
            Ok(true) => {}
            Ok(false) => return Err(result.msg),
            Err(e) => return Err(err(e)),
        }
    }
    Ok(result)
}

/// One beat. Returns the delay until the next one.
pub async fn beat_once(state: &AppState, monitor: &Monitor, ls: &mut LoopState) -> anyhow::Result<StdDuration> {
    let db = &state.db;
    let mut interval = i64::from(monitor.interval.max(1));
    let is_push = monitor.kind == "push";

    if ls.prev.is_none() || is_push {
        ls.prev = latest_heartbeat(db, monitor.id).await?;
        if let Some(p) = &ls.prev {
            ls.retries = p.retries;
        }
    }
    let first = ls.prev.is_none();
    let prev_status = ls.prev.as_ref().map(|p| p.status);
    let now = Utc::now();

    let mut monitor = monitor.clone();
    // Runtime patch: timeout 0 -> 80% of the interval; also keep it finite for Duration.
    if !monitor.timeout.is_finite() || monitor.timeout <= 0.0 {
        monitor.timeout = f64::from(monitor.interval.max(1)) * 0.8;
    }
    monitor.timeout = monitor.timeout.min(24.0 * 3600.0);

    let mut bean = Heartbeat {
        monitor_id: monitor.id,
        time: now,
        status: if monitor.upside_down { flip(Status::Down) } else { Status::Down },
        down_count: ls.prev.as_ref().map_or(0, |p| p.down_count),
        duration: ls.prev.as_ref().map_or(0, |p| i32::try_from(((now - p.time).num_milliseconds() + 500).div_euclid(1000)).unwrap_or(i32::MAX)),
        ..Default::default()
    };
    let mut tls = None;

    let outcome = if crate::maintenance::is_under_maintenance(db, monitor.id).await? {
        bean.msg = "Monitor under maintenance".into();
        bean.status = Status::Maintenance;
        Ok(())
    } else {
        match run_check(state, &monitor, ls.prev.as_ref(), now).await {
            Ok(_) if is_push => {
                // A push arrived in time: nothing to store, keep the interval fixed.
                ls.retries = 0;
                let elapsed = (Utc::now() - now).num_milliseconds();
                return Ok(StdDuration::from_millis(u64::try_from((interval * 1000 - elapsed).max(1)).unwrap_or(1)));
            }
            Ok(r) => {
                bean.status = r.status;
                bean.msg = r.msg;
                bean.ping = r.ping;
                tls = r.tls;
                if monitor.upside_down {
                    bean.status = flip(bean.status);
                    if bean.status == Status::Down {
                        bean.msg = "Flip UP to DOWN".into();
                    }
                }
                // A custom DOWN status (manual type) keeps its message and skips retries, as upstream.
                if monitor.upside_down && bean.status == Status::Down { Err(bean.msg.clone()) } else { Ok(()) }
            }
            Err(msg) => {
                if is_push && first {
                    bean.duration = monitor.interval;
                }
                Err(msg)
            }
        }
    };

    match outcome {
        Ok(()) => ls.retries = 0,
        Err(msg) => {
            bean.msg = msg;
            let json_query_no_retry = monitor.kind == "json-query"
                && monitor.config.get("retryOnlyOnStatusCodeFailure").and_then(Value::as_bool) == Some(true);
            // Upside-down failures are UP; json-query evaluation failures may skip retries.
            if (monitor.upside_down && bean.status == Status::Up)
                || (json_query_no_retry && bean.msg.contains("JSON query does not pass"))
            {
                ls.retries = 0;
            } else if monitor.max_retries > 0 && ls.retries < monitor.max_retries {
                ls.retries += 1;
                bean.status = Status::Pending;
            } else {
                ls.retries += 1;
            }
        }
    }
    bean.retries = ls.retries;

    if let Some(info) = &tls
        && let Err(e) = crate::tls::handle(state, &monitor, info).await
    {
        tracing::warn!("monitor {}: TLS info: {e:#}", monitor.id);
    }

    if is_important_beat(first, prev_status, bean.status) {
        bean.important = true;
        if is_important_for_notification(first, prev_status, bean.status) {
            send_notification(state, first, &monitor, &bean).await;
        }
        bean.down_count = 0;
    } else if bean.status == Status::Down && monitor.resend_interval > 0 {
        bean.down_count += 1;
        if bean.down_count >= monitor.resend_interval {
            send_notification(state, first, &monitor, &bean).await;
            bean.down_count = 0;
        }
    }

    if bean.status == Status::Pending && monitor.retry_interval > 0 {
        interval = i64::from(monitor.retry_interval);
    }

    // Store the beat and its stats together, so a cancel cannot split them.
    let state2 = state.clone();
    let mut bean2 = bean.clone();
    let stored = tokio::spawn(async move {
        bean2.id = sqlx::query_scalar(
            "INSERT INTO heartbeats (monitor_id, status, msg, time, ping, duration, important, retries, down_count)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9) RETURNING id",
        )
        .bind(bean2.monitor_id)
        .bind(i16::from(bean2.status))
        .bind(&bean2.msg)
        .bind(bean2.time)
        .bind(bean2.ping)
        .bind(bean2.duration)
        .bind(bean2.important)
        .bind(bean2.retries)
        .bind(bean2.down_count)
        .fetch_one(&state2.db)
        .await?;
        crate::uptime::record(&state2.db, bean2.monitor_id, bean2.status, bean2.ping, bean2.time).await?;
        anyhow::Ok(bean2)
    })
    .await??;
    bean = stored;

    let hour = crate::uptime::Period::Hour.key(now);
    if ls.last_prune_hour != Some(hour) {
        ls.last_prune_hour = Some(hour);
        crate::uptime::prune(db, monitor.id, now).await?;
    }

    let _ = state.events.send(LiveEvent::Heartbeat(bean.clone()));
    match crate::uptime::summary(db, monitor.id).await {
        Ok(s) => {
            let _ = state.events.send(LiveEvent::Uptime(s));
        }
        Err(e) => tracing::warn!("monitor {}: uptime summary: {e:#}", monitor.id),
    }
    match bean.status {
        Status::Up => tracing::debug!("Monitor #{} '{}': Successful Response: {:?} ms", monitor.id, monitor.name, bean.ping),
        Status::Pending => tracing::warn!(
            "Monitor #{} '{}': Pending: {} | Max retries: {} | Retry: {} | Retry Interval: {} seconds | Type: {}",
            monitor.id, monitor.name, bean.msg, monitor.max_retries, ls.retries, interval, monitor.kind
        ),
        Status::Maintenance => tracing::warn!("Monitor #{} '{}': Under Maintenance | Type: {}", monitor.id, monitor.name, monitor.kind),
        Status::Down => tracing::warn!(
            "Monitor #{} '{}': Failing: {} | Interval: {} seconds | Type: {} | Down Count: {} | Resend Interval: {}",
            monitor.id, monitor.name, bean.msg, interval, monitor.kind, bean.down_count, monitor.resend_interval
        ),
    }

    let time = bean.time;
    ls.prev = Some(bean);
    let elapsed = (Utc::now() - time).num_milliseconds();
    Ok(StdDuration::from_millis(u64::try_from((interval * 1000 - elapsed).max(1)).unwrap_or(1)))
}

#[cfg(test)]
mod tests {
    //! The upstream truth tables of isImportantBeat / isImportantForNotification.
    use super::*;
    use Status::{Down, Maintenance, Pending, Up};

    const ALL: [Status; 4] = [Down, Up, Pending, Maintenance];

    #[test]
    fn first_beat_is_always_important() {
        for s in ALL {
            assert!(is_important_beat(true, None, s));
            assert!(is_important_for_notification(true, None, s));
        }
    }

    #[test]
    fn important_beat_table() {
        let important = [
            (Up, Down),
            (Pending, Down),
            (Down, Up),
            (Maintenance, Up),
            (Maintenance, Down),
            (Down, Maintenance),
            (Up, Maintenance),
        ];
        for p in ALL {
            for c in ALL {
                assert_eq!(is_important_beat(false, Some(p), c), important.contains(&(p, c)), "{p:?} -> {c:?}");
            }
        }
    }

    #[test]
    fn important_for_notification_table() {
        let important = [(Up, Down), (Pending, Down), (Down, Up), (Maintenance, Down)];
        for p in ALL {
            for c in ALL {
                assert_eq!(is_important_for_notification(false, Some(p), c), important.contains(&(p, c)), "{p:?} -> {c:?}");
            }
        }
    }

    #[test]
    fn http_client_builds_for_every_proxy_protocol() {
        let monitor = Monitor { ignore_tls: true, timeout: 5.0, ..Default::default() };
        for protocol in ["http", "https", "socks", "socks5", "socks5h", "socks4"] {
            let proxy = Proxy {
                protocol: protocol.into(),
                host: "proxy.local".into(),
                port: 3128,
                auth: true,
                username: Some("us:er".into()),
                password: Some("p@ss:w/rd".into()),
                ..Default::default()
            };
            assert!(http_client(&monitor, Some(&proxy)).is_ok(), "{protocol}");
        }
        assert!(http_client(&monitor, None).is_ok());
    }

    #[test]
    fn flip_status() {
        assert_eq!(flip(Up), Down);
        assert_eq!(flip(Down), Up);
        assert_eq!(flip(Pending), Pending);
        assert_eq!(flip(Maintenance), Maintenance);
    }
}
