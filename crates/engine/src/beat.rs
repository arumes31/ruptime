//! One monitor check cycle (upstream `Monitor.start()` / `beat()`), driven by `crate::run`.
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, OnceLock};
use std::time::Duration as StdDuration;

use chrono::{DateTime, Utc};
use ruptime_core::{
    DockerHost, Heartbeat, JsonMap, LiveEvent, Monitor, MonitorTag, Notification, Proxy,
    RemoteBrowser, Status,
};
use ruptime_plugin::{CheckContext, CheckFailure, CheckResult, NotifyContext, TlsInfo};
use ruptime_state::AppState;
use serde_json::Value;
use sqlx::{PgPool, Row};

/// State carried between beats of one monitor task.
#[derive(Debug, Default)]
pub struct LoopState {
    pub prev: Option<Heartbeat>,
    pub retries: i32,
    last_prune_hour: Option<i64>,
    /// Above the monitor's `slowResponseMs` at the last UP beat.
    slow: bool,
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
    first
        || matches!(
            (prev, cur),
            (Some(Maintenance), Down) | (Some(Up), Down) | (Some(Down), Up) | (Some(Pending), Down)
        )
}

/// Opt-in notices besides DOWN/UP: the first failed check while retries remain (`notifyPending`), and
/// UP responses crossing `slowResponseMs` in either direction.
fn early_notice(
    m: &Monitor,
    prev: Option<Status>,
    bean: &Heartbeat,
    slow: &mut bool,
) -> Option<Heartbeat> {
    if prev == Some(Status::Up)
        && bean.status == Status::Pending
        && m.config.get("notifyPending").and_then(Value::as_bool) == Some(true)
    {
        return Some(bean.clone());
    }
    let Some(limit) = m
        .config
        .get("slowResponseMs")
        .and_then(Value::as_f64)
        .filter(|l| *l > 0.0)
    else {
        *slow = false;
        return None;
    };
    let ping = bean.ping.filter(|_| bean.status == Status::Up)?;
    if (ping > limit) == *slow {
        return None;
    }
    *slow = ping > limit;
    let mut n = bean.clone();
    (n.msg, n.notice) = if *slow {
        (
            format!("Slow response: {ping:.0} ms, above the limit of {limit:.0} ms"),
            Some("slow"),
        )
    } else {
        (
            format!("Response time back to normal: {ping:.0} ms"),
            Some("fast"),
        )
    };
    Some(n)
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
    let Some(r) = sqlx::query("SELECT * FROM monitors WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await?
    else {
        return Ok(None);
    };
    let config: Value = r.try_get("config")?;
    // Upstream getAllPath: "Grandparent / Parent / Name".
    let mut group_names: Vec<String> = sqlx::query_scalar(
        "WITH RECURSIVE chain(id, parent_id, name, depth) AS (
             SELECT id, parent_id, name, 0 FROM monitors WHERE id = $1
             UNION ALL
             SELECT m.id, m.parent_id, m.name, c.depth + 1 FROM monitors m JOIN chain c ON m.id = c.parent_id WHERE c.depth < 100
         ) SELECT name FROM chain ORDER BY depth DESC",
    )
    .bind(id)
    .fetch_all(db)
    .await?;
    let path_name = group_names.join(" / ");
    // The last element is the monitor itself.
    group_names.pop();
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
        notification_delays: Default::default(),
        tags,
        created_at: r.try_get("created_at")?,
        path_name: Some(path_name),
        group_names,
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
    let exists: Option<i64> = sqlx::query_scalar("SELECT id FROM monitors WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await?;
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
        response: r.try_get("response")?,
        notice: None,
    })
}

async fn latest_heartbeat(db: &PgPool, monitor_id: i64) -> anyhow::Result<Option<Heartbeat>> {
    let row = sqlx::query(
        "SELECT * FROM heartbeats WHERE monitor_id = $1 ORDER BY time DESC, id DESC LIMIT 1",
    )
    .bind(monitor_id)
    .fetch_optional(db)
    .await?;
    row.as_ref().map(row_heartbeat).transpose()
}

/// Notifications attached to the monitor. As upstream `getNotificationList`, `active` is not
/// looked at (the UI has no switch for it).
pub(crate) async fn notification_list(
    db: &PgPool,
    monitor_id: i64,
) -> anyhow::Result<Vec<Notification>> {
    let rows = sqlx::query(
        "SELECT n.id, n.name, n.provider, n.config, n.active, n.is_default FROM notifications n
         JOIN monitor_notifications mn ON mn.notification_id = n.id WHERE mn.monitor_id = $1 ORDER BY n.id",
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

/// Latest status and label of each active direct child (no beat yet -> PENDING, as upstream's
/// group type), plus the number of paused direct children.
async fn children_statuses(
    db: &PgPool,
    monitor_id: i64,
) -> anyhow::Result<(Vec<Status>, Vec<String>, usize)> {
    let rows = sqlx::query(
        "SELECT m.id, m.name, m.active, (SELECT h.status FROM heartbeats h WHERE h.monitor_id = m.id ORDER BY h.time DESC, h.id DESC LIMIT 1) AS status
         FROM monitors m WHERE m.parent_id = $1 ORDER BY m.id",
    )
    .bind(monitor_id)
    .fetch_all(db)
    .await?;
    let mut statuses = Vec::with_capacity(rows.len());
    let mut names = Vec::with_capacity(rows.len());
    let mut paused = 0;
    for r in &rows {
        if !r.try_get::<bool, _>("active")? {
            paused += 1;
            continue;
        }
        let status: Option<i16> = r.try_get("status")?;
        statuses.push(
            status
                .and_then(|s| Status::try_from(s).ok())
                .unwrap_or(Status::Pending),
        );
        let name: String = r.try_get("name")?;
        names.push(if name.is_empty() {
            format!("#{}", r.try_get::<i64, _>("id")?)
        } else {
            name
        });
    }
    Ok((statuses, names, paused))
}

/// All settings as one map (upstream keys), read at most every [`SETTINGS_TTL`]: every check needs
/// them, and one query per check adds up with thousands of monitors.
/// shortcut: a changed setting reaches checks within 5 s; invalidate on save if that ever matters.
async fn load_settings(db: &PgPool) -> anyhow::Result<JsonMap> {
    static CACHE: Mutex<Option<(std::time::Instant, JsonMap)>> = Mutex::new(None);
    if let Ok(c) = CACHE.lock()
        && let Some((at, map)) = c.as_ref()
        && at.elapsed() < SETTINGS_TTL
    {
        return Ok(map.clone());
    }
    let rows: Vec<(String, Value)> = sqlx::query_as("SELECT key, value FROM settings")
        .fetch_all(db)
        .await?;
    let map: JsonMap = rows.into_iter().collect();
    if let Ok(mut c) = CACHE.lock() {
        *c = Some((std::time::Instant::now(), map.clone()));
    }
    Ok(map)
}

const SETTINGS_TTL: StdDuration = StdDuration::from_secs(5);
/// Live uptime summaries are sent in batches this often instead of after every beat.
const UPTIME_BATCH: StdDuration = StdDuration::from_secs(2);

/// The monitor's proxy; an inactive proxy is not used (upstream `proxy && proxy.active`).
async fn load_proxy(db: &PgPool, id: i64) -> anyhow::Result<Option<Proxy>> {
    let row = sqlx::query("SELECT id, protocol, host, port, auth, username, password, active, is_default FROM proxies WHERE id = $1 AND active")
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
            active: r.try_get("active")?,
            is_default: r.try_get("is_default")?,
            apply_existing: false,
        })
    })
    .transpose()
}

async fn load_docker_host(db: &PgPool, id: i64) -> anyhow::Result<Option<DockerHost>> {
    let row =
        sqlx::query("SELECT id, name, docker_type, docker_daemon FROM docker_hosts WHERE id = $1")
            .bind(id)
            .fetch_optional(db)
            .await?;
    row.map(|r| {
        Ok(DockerHost {
            id: r.try_get("id")?,
            name: r.try_get("name")?,
            docker_type: r.try_get("docker_type")?,
            docker_daemon: r.try_get("docker_daemon")?,
        })
    })
    .transpose()
}

async fn load_remote_browser(db: &PgPool, id: i64) -> anyhow::Result<Option<RemoteBrowser>> {
    let row = sqlx::query("SELECT id, name, url FROM remote_browsers WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await?;
    row.map(|r| {
        Ok(RemoteBrowser {
            id: r.try_get("id")?,
            name: r.try_get("name")?,
            url: r.try_get("url")?,
        })
    })
    .transpose()
}

/// Per-monitor HTTP client: proxy, `ignore_tls`, timeout and the user agent.
pub(crate) fn http_client(
    monitor: &Monitor,
    proxy: Option<&Proxy>,
) -> anyhow::Result<reqwest::Client> {
    // Built once per distinct setting and shared (a reqwest client is a cheap handle to a pool);
    // building one per check loads the TLS roots every time.
    static CLIENTS: OnceLock<Mutex<HashMap<String, reqwest::Client>>> = OnceLock::new();
    let key = format!(
        "{}|{}|{:?}",
        monitor.timeout,
        monitor.ignore_tls,
        proxy.map(|p| (
            &p.protocol,
            &p.host,
            p.port,
            p.auth,
            &p.username,
            &p.password
        ))
    );
    let clients = CLIENTS.get_or_init(Default::default);
    if let Some(c) = clients.lock().ok().and_then(|m| m.get(&key).cloned()) {
        return Ok(c);
    }
    let client = build_http_client(monitor, proxy)?;
    if let Ok(mut m) = clients.lock() {
        m.insert(key, client.clone());
    }
    Ok(client)
}

fn build_http_client(monitor: &Monitor, proxy: Option<&Proxy>) -> anyhow::Result<reqwest::Client> {
    let mut b = reqwest::Client::builder()
        .user_agent(ruptime_plugin::notify_util::USER_AGENT)
        .timeout(StdDuration::from_secs_f64(monitor.timeout.max(0.001)))
        .tls_danger_accept_invalid_certs(monitor.ignore_tls);
    if let Some(p) = proxy {
        // upstream (socks-proxy-agent) treats "socks" as SOCKS5 with remote DNS
        let scheme = if p.protocol == "socks" {
            "socks5h"
        } else {
            p.protocol.as_str()
        };
        let mut url = url::Url::parse(&format!("{scheme}://{}:{}", p.host, p.port))?;
        if p.auth {
            url.set_username(p.username.as_deref().unwrap_or_default())
                .map_err(|()| anyhow::anyhow!("invalid proxy username"))?;
            url.set_password(p.password.as_deref())
                .map_err(|()| anyhow::anyhow!("invalid proxy password"))?;
        }
        b = b.proxy(reqwest::Proxy::all(url.as_str())?);
    }
    Ok(b.build()?)
}

pub(crate) async fn setting_string(db: &PgPool, key: &str) -> Option<String> {
    match ruptime_state::get_setting(db, key).await {
        Ok(Some(Value::String(s))) if !s.is_empty() => Some(s),
        _ => None,
    }
}

/// Flap detection: this many status changes inside [`FLAP_WINDOW_MIN`] minutes mute the monitor's
/// notifications until it has gone that long without a change.
const FLAP_CHANGES: i64 = 4;
const FLAP_WINDOW_MIN: i64 = 10;

fn flapping() -> &'static Mutex<std::collections::HashSet<i64>> {
    static SET: OnceLock<Mutex<std::collections::HashSet<i64>>> = OnceLock::new();
    SET.get_or_init(Default::default)
}

/// Marks or clears a monitor as flapping; called once its beat is stored.
fn set_flapping(monitor_id: i64, on: bool) {
    if let Ok(mut s) = flapping().lock() {
        if on {
            s.insert(monitor_id);
        } else {
            s.remove(&monitor_id);
        }
    }
}

/// What flapping does to a pending notification of `bean` (not stored yet): an important change
/// that starts a flap is sent once as a flapping notice, later ones are dropped; the first beat
/// after the window went quiet sends the settled status. Returns the flapping state to record
/// with [`set_flapping`] once the beat is stored (so a failed store cannot swallow the notice).
async fn apply_flap(
    db: &PgPool,
    monitor_id: i64,
    bean: &Heartbeat,
    notify: &mut Option<Heartbeat>,
) -> Option<bool> {
    let was = flapping().lock().is_ok_and(|s| s.contains(&monitor_id));
    if !bean.important && !was {
        return None;
    }
    let since = bean.time - chrono::Duration::minutes(FLAP_WINDOW_MIN);
    let earlier: i64 = match sqlx::query_scalar(
        "SELECT count(*) FROM heartbeats WHERE monitor_id = $1 AND important AND time > $2",
    )
    .bind(monitor_id)
    .bind(since)
    .fetch_one(db)
    .await
    {
        Ok(n) => n,
        Err(e) => {
            tracing::warn!("monitor {monitor_id}: flap check failed: {e:#}");
            return None;
        }
    };
    let changes = earlier + i64::from(bean.important);
    match (was, changes >= FLAP_CHANGES) {
        // Muting starts only with a notice; a change that sends nothing (e.g. into maintenance) waits.
        (false, true) if notify.is_some() => {
            if let Some(n) = notify.as_mut() {
                n.msg = format!(
                    "Flapping: {changes} status changes in {FLAP_WINDOW_MIN} minutes, notifications paused until it is stable. {}",
                    n.msg
                );
                n.notice = Some("flapping");
            }
            Some(true)
        }
        (false, _) => None,
        // Quiet for a whole window (only this change, or none): report where it settled.
        (true, _) if changes <= i64::from(bean.important) => {
            let mut n = bean.clone();
            n.msg = format!("Stable again after flapping. {}", bean.msg);
            n.notice = Some("stable");
            *notify = Some(n);
            Some(false)
        }
        (true, _) => {
            *notify = None;
            None
        }
    }
}

/// Upstream `Monitor.sendNotification`.
async fn send_notification(state: &AppState, first: bool, monitor: &Monitor, beat: &Heartbeat) {
    if first && beat.status != Status::Down {
        return;
    }
    let text = match (beat.notice, beat.status) {
        (Some("slow"), _) => "🐢 Slow",
        (Some("fast"), _) => "✅ Normal",
        (_, Status::Pending) => "🟡 Pending",
        (_, Status::Up) => "✅ Up",
        _ => "🔴 Down",
    };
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
    // Same for every channel: built once.
    let ctx = notify_context(state, monitor, &hb, msg.clone()).await;
    let links = links(&state.db, monitor.id).await;
    let down = beat.status == Status::Down;
    let outage = if down {
        outage_start(&state.db, monitor.id, beat).await.map(|o| o.0)
    } else {
        None
    };
    let now = local_now(&ctx.timezone);
    let Some(mut links) = links else {
        // Routing state unknown: every channel gets it, as before per-link delays existed.
        for n in &list {
            deliver(state, n, monitor, &hb, &msg, ctx.clone()).await;
        }
        return;
    };
    if down && beat.important {
        // An outage that ended unnotified (via maintenance) must not leave channels marked as alerted.
        if let Some(o) = outage {
            forget_other_outages(&state.db, monitor.id, o).await;
        }
        for l in links.values_mut() {
            if l.alerted != outage {
                l.alerted = None;
            }
        }
    }
    for n in &list {
        let link = links.get(&n.id).copied().unwrap_or_default();
        let send = if down {
            // Delayed links are alerted by `send_delayed`; resends reach them once they were alerted.
            (link.delay == 0 || (link.alerted.is_some() && link.alerted == outage))
                && channel_allows(n, monitor, now)
        } else if link.alerted.is_some() {
            // Recoveries (and "stable again" notices) go where the DOWN went.
            beat.important || beat.status == Status::Up
        } else if beat.important {
            false
        } else {
            // Notices on a steady beat (stable after flapping) go to the immediate channels.
            link.delay == 0 && channel_allows(n, monitor, now)
        };
        if !send {
            continue;
        }
        deliver(state, n, monitor, &hb, &msg, ctx.clone()).await;
        if down && link.delay == 0 && outage.is_some() {
            mark_alerted(&state.db, monitor.id, Some(n.id), outage).await;
        }
    }
    if !down && (beat.important || beat.status == Status::Up) {
        mark_alerted(&state.db, monitor.id, None, None).await;
    }
}

/// Sends one notification; a failure is queued for retry.
async fn deliver(
    state: &AppState,
    n: &Notification,
    monitor: &Monitor,
    hb: &Heartbeat,
    msg: &str,
    ctx: NotifyContext,
) {
    match crate::notify::send(state, n, ctx).await {
        Ok(_) => crate::queue::superseded(&state.db, n.id, monitor.id, None).await,
        Err(e) => {
            tracing::error!(
                "Cannot send notification to {}: {e:#}; queued for retry",
                n.name
            );
            crate::queue::enqueue(&state.db, n.id, monitor.id, hb, msg, &e).await;
        }
    }
}

/// Alerting state of one monitor/channel link.
#[derive(Clone, Copy, Default)]
struct Link {
    delay: i32,
    alerted: Option<i64>,
}

/// `None` when the read fails: callers must not take that for "no delay, never alerted".
async fn links(db: &PgPool, monitor_id: i64) -> Option<HashMap<i64, Link>> {
    sqlx::query_as::<_, (i64, i32, Option<i64>)>(
        "SELECT notification_id, delay_minutes, alerted_down_id FROM monitor_notifications WHERE monitor_id = $1",
    )
    .bind(monitor_id)
    .fetch_all(db)
    .await
    .inspect_err(|e| tracing::error!("monitor {monitor_id}: cannot load notification links: {e}"))
    .ok()
    .map(|rows| {
        rows.into_iter()
            .map(|(id, delay, alerted)| (id, Link { delay, alerted }))
            .collect()
    })
}

/// Records that channel `nid` (every channel when `None`) was alerted about outage `outage`.
async fn mark_alerted(db: &PgPool, monitor_id: i64, nid: Option<i64>, outage: Option<i64>) {
    let res = sqlx::query(
        "UPDATE monitor_notifications SET alerted_down_id = $3 WHERE monitor_id = $1 AND ($2::bigint IS NULL OR notification_id = $2)",
    )
    .bind(monitor_id)
    .bind(nid)
    .bind(outage)
    .execute(db)
    .await;
    if let Err(e) = res {
        tracing::error!("monitor {monitor_id}: cannot record alerted channels: {e}");
    }
}

async fn forget_other_outages(db: &PgPool, monitor_id: i64, outage: i64) {
    let res = sqlx::query(
        "UPDATE monitor_notifications SET alerted_down_id = NULL WHERE monitor_id = $1 AND alerted_down_id IS DISTINCT FROM $2",
    )
    .bind(monitor_id)
    .bind(outage)
    .execute(db)
    .await;
    if let Err(e) = res {
        tracing::error!("monitor {monitor_id}: cannot reset alerted channels: {e}");
    }
}

/// The important DOWN beat that opened the outage `beat` belongs to: (id, time).
async fn outage_start(
    db: &PgPool,
    monitor_id: i64,
    beat: &Heartbeat,
) -> Option<(i64, DateTime<Utc>)> {
    if beat.important {
        return (beat.status == Status::Down).then_some((beat.id, beat.time));
    }
    sqlx::query_as::<_, (i64, DateTime<Utc>, i16)>(
        "SELECT id, time, status FROM heartbeats WHERE monitor_id = $1 AND important AND time <= $2 ORDER BY time DESC, id DESC LIMIT 1",
    )
    .bind(monitor_id)
    .bind(beat.time)
    .fetch_optional(db)
    .await
    .inspect_err(|e| tracing::error!("monitor {monitor_id}: cannot load outage start: {e}"))
    .ok()
    .flatten()
    .filter(|r| r.2 == Status::Down as i16)
    .map(|r| (r.0, r.1))
}

/// Wall-clock time in the server timezone (active hours of channels).
fn local_now(tz: &str) -> chrono::NaiveTime {
    let now = Utc::now();
    tz.parse::<chrono_tz::Tz>()
        .map(|tz| now.with_timezone(&tz).time())
        .unwrap_or_else(|_| now.time())
}

/// Per-channel rules: `filterTags` (only monitors with one of these tags) and active hours
/// `activeFrom`..`activeTo` ("HH:MM", server time; may wrap past midnight).
fn channel_allows(n: &Notification, monitor: &Monitor, now: chrono::NaiveTime) -> bool {
    let tags: Vec<&str> = n
        .config
        .get("filterTags")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if !tags.is_empty()
        && !monitor
            .tags
            .iter()
            .any(|t| tags.iter().any(|f| f.eq_ignore_ascii_case(&t.name)))
    {
        return false;
    }
    let time = |k: &str| {
        n.config
            .get(k)
            .and_then(Value::as_str)
            .and_then(|s| chrono::NaiveTime::parse_from_str(s, "%H:%M").ok())
    };
    match (time("activeFrom"), time("activeTo")) {
        // Equal times: no window was meant, the channel is always active.
        (Some(from), Some(to)) if from == to => true,
        (Some(from), Some(to)) if from < to => from <= now && now < to,
        (Some(from), Some(to)) => now >= from || now < to,
        _ => true,
    }
}

/// While a monitor stays down: alerts the delayed links whose delay has passed (escalation).
/// Runs on every DOWN beat that sends nothing else, so the delay resolves to the next beat after it.
async fn send_delayed(state: &AppState, monitor: &Monitor, beat: &Heartbeat) {
    let Some((outage, since)) = outage_start(&state.db, monitor.id, beat).await else {
        return;
    };
    let minutes = (beat.time - since).num_minutes();
    // A failed read escalates nothing now; the next DOWN beat tries again.
    let due: Vec<i64> = links(&state.db, monitor.id)
        .await
        .unwrap_or_default()
        .into_iter()
        .filter(|(_, l)| l.delay > 0 && i64::from(l.delay) <= minutes && l.alerted != Some(outage))
        .map(|(id, _)| id)
        .collect();
    if due.is_empty() {
        return;
    }
    let list = match notification_list(&state.db, monitor.id).await {
        Ok(l) => l,
        Err(e) => {
            tracing::error!("monitor {}: cannot load notifications: {e:#}", monitor.id);
            return;
        }
    };
    let msg = format!(
        "[{}] [🔴 Down] {} (down for {minutes} min)",
        monitor.name, beat.msg
    );
    let mut hb = beat.clone();
    if hb.msg.is_empty() {
        hb.msg = "N/A".into();
    }
    let ctx = notify_context(state, monitor, &hb, msg.clone()).await;
    let now = local_now(&ctx.timezone);
    for n in list.iter().filter(|n| due.contains(&n.id)) {
        // Outside active hours: tried again on the next beat.
        if !channel_allows(n, monitor, now) {
            continue;
        }
        deliver(state, n, monitor, &hb, &msg, ctx.clone()).await;
        mark_alerted(&state.db, monitor.id, Some(n.id), Some(outage)).await;
    }
}

/// `send_delayed` in the monitor's send order.
/// Steady DOWN beats (resends included) give delayed links their chance; muted while flapping.
fn escalate(state: &AppState, monitor: &Monitor, beat: &Heartbeat) {
    let muted = flapping().lock().is_ok_and(|s| s.contains(&monitor.id));
    if beat.status == Status::Down && !beat.important && !muted {
        spawn_delayed(state, monitor, beat);
    }
}

fn spawn_delayed(state: &AppState, monitor: &Monitor, beat: &Heartbeat) {
    let mut turn = take_turn(monitor.id);
    let (state, monitor, beat) = (state.clone(), monitor.clone(), beat.clone());
    tokio::spawn(async move {
        turn.wait().await;
        send_delayed(&state, &monitor, &beat).await;
        drop(turn);
    });
}

/// Everything a provider needs to render the message of `beat`.
pub(crate) async fn notify_context(
    state: &AppState,
    monitor: &Monitor,
    beat: &Heartbeat,
    msg: String,
) -> NotifyContext {
    // Start of the current DOWN period: this beat when it opens one, else the last important DOWN beat.
    let last_down_time = if beat.status == Status::Down && beat.important {
        Some(beat.time)
    } else {
        // Bounded by the beat's time: a retried send must not pick up a later outage.
        sqlx::query_scalar("SELECT time FROM heartbeats WHERE monitor_id = $1 AND status = 0 AND important AND time <= $2 ORDER BY time DESC LIMIT 1")
            .bind(monitor.id)
            .bind(beat.time)
            .fetch_optional(&state.db)
            .await
            .unwrap_or_else(|e| {
                tracing::debug!("monitor {}: cannot load last down time: {e}", monitor.id);
                None
            })
    };
    let base_url = setting_string(&state.db, "primaryBaseURL").await;
    let details = notify_details(state, monitor, beat, last_down_time, base_url.as_deref()).await;
    NotifyContext {
        msg,
        monitor: Some(monitor.clone()),
        heartbeat: Some(beat.clone()),
        http: state.http.clone(),
        base_url,
        timezone: crate::server_timezone(&state.db).await,
        last_down_time,
        details,
<<<<<<< HEAD
    }
}

/// Facts for rich messages: the last 48 beats up to `beat`, the first error of the outage a recovery
/// ends, and the published status pages that show the monitor. A failed lookup leaves its part out.
async fn notify_details(
    state: &AppState,
    monitor: &Monitor,
    beat: &Heartbeat,
    last_down_time: Option<chrono::DateTime<Utc>>,
    base_url: Option<&str>,
) -> serde_json::Value {
    let db = &state.db;
    let recent: Vec<(chrono::DateTime<Utc>, Option<f64>, i16)> = sqlx::query_as(
        "SELECT time, ping, status FROM (SELECT time, ping, status FROM heartbeats
             WHERE monitor_id = $1 AND time <= $2 ORDER BY time DESC LIMIT 48) r ORDER BY time",
    )
    .bind(monitor.id)
    .bind(beat.time)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    let mut out = serde_json::json!({
        "recent": recent.iter().map(|(t, p, s)| serde_json::json!([t.timestamp(), p, s])).collect::<Vec<_>>(),
    });
    if let (Status::Up, Some(start)) = (beat.status, last_down_time) {
        let first: Option<String> = sqlx::query_scalar(
            "SELECT msg FROM heartbeats WHERE monitor_id = $1 AND time = $2 AND status = 0 LIMIT 1",
        )
        .bind(monitor.id)
        .bind(start)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();
        if let Some(f) = first.filter(|f| !f.is_empty()) {
            out["firstError"] = f.into();
        }
    }
    if let Some(base) = base_url.filter(|b| !b.is_empty()) {
        let pages: Vec<(String, String)> = sqlx::query_as(
            "SELECT DISTINCT p.title, p.slug FROM status_pages p
             JOIN status_page_groups g ON g.status_page_id = p.id
             JOIN status_page_group_monitors gm ON gm.group_id = g.id
             WHERE gm.monitor_id = $1 AND p.published ORDER BY p.title LIMIT 3",
        )
        .bind(monitor.id)
        .fetch_all(db)
        .await
        .unwrap_or_default();
        let base = base.trim_end_matches('/');
        out["statusPages"] = pages
            .into_iter()
            .map(|(title, slug)| serde_json::json!({"title": title, "url": format!("{base}/status/{slug}")}))
            .collect::<Vec<_>>()
            .into();
        if beat.status == Status::Down
            && let Some(token) = pause_link(db, monitor.id).await
        {
            out["pauseUrl"] = format!("{base}/pause/{token}").into();
        }
    }
    out
}

/// A fresh single-use pause token for `monitor_id`, valid 7 days; only its SHA-256 is stored.
async fn pause_link(db: &PgPool, monitor_id: i64) -> Option<String> {
    use sha2::Digest;
    let token: String = rand::random::<[u8; 32]>()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let hash: String = sha2::Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let res = sqlx::query(
        "WITH gone AS (DELETE FROM pause_links WHERE expires_at < now() - interval '1 day')
         INSERT INTO pause_links (token_hash, monitor_id, expires_at) VALUES ($1, $2, now() + interval '7 days')",
    )
    .bind(hash)
    .bind(monitor_id)
    .execute(db)
    .await;
    match res {
        Ok(_) => Some(token),
        Err(e) => {
            tracing::warn!("monitor {monitor_id}: cannot create a pause link: {e}");
            None
        }
=======
>>>>>>> origin/main
    }
}

/// Facts for rich messages: the last 48 beats up to `beat`, the first error of the outage a recovery
/// ends, and the published status pages that show the monitor. A failed lookup leaves its part out.
async fn notify_details(
    state: &AppState,
    monitor: &Monitor,
    beat: &Heartbeat,
    last_down_time: Option<chrono::DateTime<Utc>>,
    base_url: Option<&str>,
) -> serde_json::Value {
    let db = &state.db;
    let recent: Vec<(chrono::DateTime<Utc>, Option<f64>, i16)> = sqlx::query_as(
        "SELECT time, ping, status FROM (SELECT time, ping, status FROM heartbeats
             WHERE monitor_id = $1 AND time <= $2 ORDER BY time DESC LIMIT 48) r ORDER BY time",
    )
    .bind(monitor.id)
    .bind(beat.time)
    .fetch_all(db)
    .await
    .unwrap_or_default();
    let mut out = serde_json::json!({
        "recent": recent.iter().map(|(t, p, s)| serde_json::json!([t.timestamp(), p, s])).collect::<Vec<_>>(),
    });
    if let (Status::Up, Some(start)) = (beat.status, last_down_time) {
        let first: Option<String> = sqlx::query_scalar(
            "SELECT msg FROM heartbeats WHERE monitor_id = $1 AND time = $2 AND status = 0 LIMIT 1",
        )
        .bind(monitor.id)
        .bind(start)
        .fetch_optional(db)
        .await
        .ok()
        .flatten();
        if let Some(f) = first.filter(|f| !f.is_empty()) {
            out["firstError"] = f.into();
        }
    }
    if let Some(base) = base_url.filter(|b| !b.is_empty()) {
        let pages: Vec<(String, String)> = sqlx::query_as(
            "SELECT DISTINCT p.title, p.slug FROM status_pages p
             JOIN status_page_groups g ON g.status_page_id = p.id
             JOIN status_page_group_monitors gm ON gm.group_id = g.id
             WHERE gm.monitor_id = $1 AND p.published ORDER BY p.title LIMIT 3",
        )
        .bind(monitor.id)
        .fetch_all(db)
        .await
        .unwrap_or_default();
        let base = base.trim_end_matches('/');
        out["statusPages"] = pages
            .into_iter()
            .map(|(title, slug)| serde_json::json!({"title": title, "url": format!("{base}/status/{slug}")}))
            .collect::<Vec<_>>()
            .into();
    }
    out
}

/// A stored heartbeat by id, `None` when it is gone (pruned, monitor cleared).
pub(crate) async fn heartbeat_by_id(db: &PgPool, id: i64) -> anyhow::Result<Option<Heartbeat>> {
    let row = sqlx::query("SELECT * FROM heartbeats WHERE id = $1")
        .bind(id)
        .fetch_optional(db)
        .await?;
    row.as_ref().map(row_heartbeat).transpose()
}

/// `send_notification` in its own task: aborting the beat task (monitor edit) cannot cut it off.
fn spawn_notification(
    state: &AppState,
    first: bool,
    monitor: &Monitor,
    beat: Heartbeat,
) -> tokio::task::JoinHandle<()> {
    let mut turn = take_turn(monitor.id);
    let (state, monitor) = (state.clone(), monitor.clone());
    tokio::spawn(async move {
        turn.wait().await;
        send_notification(&state, first, &monitor, &beat).await;
        drop(turn);
    })
}

/// A place in a monitor's send order. Sends of one monitor (live and retried) go out one after the
/// other in the order their turns were taken, so a slow DOWN cannot arrive after the UP behind it.
/// Counts as a running send for [`crate::drain`] until dropped.
pub(crate) struct Turn {
    prev: Option<tokio::sync::oneshot::Receiver<()>>,
    _done: tokio::sync::oneshot::Sender<()>,
}

/// Takes the next turn of `monitor_id` (synchronously, so turns follow the caller's order).
pub(crate) fn take_turn(monitor_id: i64) -> Turn {
    static LAST: OnceLock<Mutex<HashMap<i64, tokio::sync::oneshot::Receiver<()>>>> =
        OnceLock::new();
    let (done, wait) = tokio::sync::oneshot::channel::<()>();
    let prev = LAST
        .get_or_init(Default::default)
        .lock()
        .ok()
        .and_then(|mut m| m.insert(monitor_id, wait));
    crate::IN_FLIGHT.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    Turn { prev, _done: done }
}

impl Turn {
    /// Waits until the previous send of the monitor finished (or was dropped).
    pub(crate) async fn wait(&mut self) {
        if let Some(prev) = self.prev.take() {
            let _ = prev.await;
        }
    }
}

impl Drop for Turn {
    fn drop(&mut self) {
        crate::IN_FLIGHT.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// A failed check: DOWN with `msg`, plus what the type reported in a `CheckFailure`.
#[derive(Debug, Default)]
struct Failed {
    msg: String,
    response: Option<String>,
    // Boxed: keeps the error small next to `CheckResult`.
    tls: Option<Box<TlsInfo>>,
}

impl From<String> for Failed {
    fn from(msg: String) -> Self {
        Failed {
            msg,
            ..Default::default()
        }
    }
}

/// Outer limit of one check. Every type bounds itself (by `timeout`, by 80% of the interval, or
/// by a fixed limit of up to a minute, some of them twice in a row); this is only a net for a
/// check that hangs, so it must never fire before any of those.
fn check_guard(monitor: &Monitor) -> StdDuration {
    let own = monitor
        .timeout
        .max(f64::from(monitor.interval.max(1)) * 0.8);
    StdDuration::from_secs_f64(own * 2.0 + 70.0)
}

/// `monitors.conditions` may hold the array itself or (imports, API clients) its JSON text.
fn conditions_value(raw: &Value) -> Value {
    match raw {
        Value::String(s) => serde_json::from_str(s).unwrap_or(Value::Null),
        other => other.clone(),
    }
}

/// Upstream `saveResponseData` and its callers: a failure body is kept when `saveErrorResponse`
/// (default on) is set, a success body only when `saveResponse` is set as well. Longer than
/// `responseMaxLength` (default 1024) characters is cut and marked.
fn saved_response(config: &JsonMap, body: Option<String>, success: bool) -> Option<String> {
    let flag =
        |key: &str, default: bool| config.get(key).and_then(Value::as_bool).unwrap_or(default);
    if !flag("saveErrorResponse", true) || (success && !flag("saveResponse", false)) {
        return None;
    }
    let body = body?;
    let max = config
        .get("responseMaxLength")
        .and_then(Value::as_f64)
        .map_or(1024, |n| n.max(0.0) as usize);
    Some(match body.char_indices().nth(max) {
        Some((cut, _)) => format!("{}... (truncated)", &body[..cut]),
        None => body,
    })
}

/// Run the type's check, then monitor conditions. `Err` = DOWN with that message.
async fn run_check(
    state: &AppState,
    monitor: &Monitor,
    prev: Option<&Heartbeat>,
    now: DateTime<Utc>,
) -> Result<CheckResult, Failed> {
    let ty = state
        .monitors
        .get(&monitor.kind)
        .ok_or_else(|| Failed::from("Unknown Monitor Type".to_string()))?;
    let db = &state.db;
    let err = |e: anyhow::Error| Failed::from(format!("{e:#}"));
    let proxy = match monitor.proxy_id {
        Some(id) => load_proxy(db, id).await.map_err(err)?,
        None => None,
    };
    let (children, child_names, children_paused) = if monitor.kind == "group" {
        children_statuses(db, monitor.id).await.map_err(err)?
    } else {
        (vec![], vec![], 0)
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
        children,
        child_names,
        children_paused,
        data_dir: state.config.data_dir.clone(),
        settings: load_settings(db).await.map_err(err)?,
        state: sqlx::query_scalar::<_, Option<Value>>(
            "SELECT check_state FROM monitors WHERE id = $1",
        )
        .bind(monitor.id)
        .fetch_optional(db)
        .await
        .map_err(|e| err(e.into()))?
        .flatten(),
        last_heartbeat: prev.cloned(),
        now,
        monitor: monitor.clone(),
    };
    let started = std::time::Instant::now();
    let guard = check_guard(monitor);
    let mut result = match tokio::time::timeout(guard, ty.check(&ctx)).await {
        Err(_) => {
            return Err(Failed::from(format!(
                "timeout by AbortSignal ({}s)",
                guard.as_secs()
            )));
        }
        Ok(r) => r.map_err(|e| {
            let failure = e.downcast_ref::<CheckFailure>();
            Failed {
                response: failure.and_then(|f| f.response.clone()),
                tls: failure.and_then(|f| f.tls.clone()).map(Box::new),
                msg: format!("{e:#}"),
            }
        })?,
    };
    if result.ping.is_none() {
        result.ping = Some(started.elapsed().as_secs_f64() * 1000.0);
    }
    // Saved before conditions, like upstream DNS updates dns_last_result before evaluating them.
    if let Some(s) = result.state.take()
        && let Err(e) = sqlx::query("UPDATE monitors SET check_state = $2 WHERE id = $1")
            .bind(monitor.id)
            .bind(&s)
            .execute(db)
            .await
    {
        tracing::warn!("monitor {}: cannot save check state: {e}", monitor.id);
    }
    let conditions = conditions_value(&monitor.conditions);
    if ty.supports_conditions() && conditions.as_array().is_some_and(|c| !c.is_empty()) {
        match crate::conditions::evaluate(&conditions, &result.vars) {
            Ok(true) => {}
            Ok(false) => return Err(conditions_failed_msg(&monitor.kind, &result).into()),
            Err(e) => return Err(err(e)),
        }
    }
    Ok(result)
}

/// Upstream's per-type message when conditions are not met.
fn conditions_failed_msg(kind: &str, r: &CheckResult) -> String {
    let var = |k: &str| {
        r.vars
            .get(k)
            .map(crate::conditions::js_string)
            .unwrap_or_default()
    };
    match kind {
        "mysql" | "sqlserver" | "oracledb" => format!(
            "Query result did not meet the specified conditions ({})",
            var("result")
        ),
        "mqtt" => format!(
            "Conditions not met - Topic: {}; Message: {}",
            var("topic"),
            var("message")
        ),
        _ => r.msg.clone(),
    }
}

/// Store the heartbeat and its stats in one transaction; sets `bean.id`.
/// Dropping the future (task cancelled) rolls the transaction back.
async fn store(state: &AppState, bean: &mut Heartbeat) -> anyhow::Result<()> {
    let started = std::time::Instant::now();
    let mut tx = state.db.begin().await?;
    bean.id = sqlx::query_scalar(
        "INSERT INTO heartbeats (monitor_id, status, msg, time, ping, duration, important, retries, down_count, response)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10) RETURNING id",
    )
    .bind(bean.monitor_id)
    .bind(i16::from(bean.status))
    .bind(&bean.msg)
    .bind(bean.time)
    .bind(bean.ping)
    .bind(bean.duration)
    .bind(bean.important)
    .bind(bean.retries)
    .bind(bean.down_count)
    .bind(&bean.response)
    .fetch_one(&mut *tx)
    .await?;
    crate::uptime::record_in(&mut tx, bean.monitor_id, bean.status, bean.ping, bean.time).await?;
    tx.commit().await?;
    crate::stats::record_store(started.elapsed());
    Ok(())
}

/// Broadcast the stored beat; the monitor's fresh uptime summary follows within [`UPTIME_BATCH`].
async fn emit(state: &AppState, bean: &Heartbeat) {
    let _ = state.events.send(LiveEvent::Heartbeat(bean.clone()));
    // The summary is several queries: skip it while nobody listens.
    if state.events.receiver_count() == 0 {
        return;
    }
    // Monitors with a new beat, per app state (its event channel), until the batch is sent.
    type Dirty = Vec<(tokio::sync::broadcast::Sender<LiveEvent>, HashSet<i64>)>;
    static DIRTY: Mutex<Dirty> = Mutex::new(Vec::new());
    let Ok(mut dirty) = DIRTY.lock() else {
        return;
    };
    if let Some((_, ids)) = dirty
        .iter_mut()
        .find(|(tx, _)| tx.same_channel(&state.events))
    {
        ids.insert(bean.monitor_id);
        return; // a flush is already scheduled
    }
    dirty.push((state.events.clone(), HashSet::from([bean.monitor_id])));
    drop(dirty);
    let state = state.clone();
    tokio::spawn(async move {
        tokio::time::sleep(UPTIME_BATCH).await;
        let ids: Vec<i64> = DIRTY
            .lock()
            .ok()
            .and_then(|mut d| {
                let at = d
                    .iter()
                    .position(|(tx, _)| tx.same_channel(&state.events))?;
                Some(d.swap_remove(at).1)
            })
            .into_iter()
            .flatten()
            .collect();
        for chunk in ids.chunks(500) {
            match crate::uptime::summary_many(&state.db, chunk).await {
                Ok(list) => {
                    for s in list {
                        let _ = state.events.send(LiveEvent::Uptime(s.uptime));
                    }
                }
                Err(e) => tracing::warn!("uptime summaries: {e:#}"),
            }
        }
    });
}

/// Next scheduled check per running monitor (upstream `monitor.nextHeartbeatTime`), read by `process_push`.
fn next_beats() -> &'static Mutex<HashMap<i64, DateTime<Utc>>> {
    static NEXT: OnceLock<Mutex<HashMap<i64, DateTime<Utc>>>> = OnceLock::new();
    NEXT.get_or_init(Default::default)
}

pub(crate) fn set_next_beat(monitor_id: i64, at: Option<DateTime<Utc>>) {
    if let Ok(mut map) = next_beats().lock() {
        match at {
            Some(t) => map.insert(monitor_id, t),
            None => map.remove(&monitor_id),
        };
    }
}

/// Per running monitor loop: by when its next beat must have finished (scheduled start, plus the
/// longest a check may run, plus slack). Only liveness reads it.
fn deadlines() -> &'static Mutex<HashMap<i64, DateTime<Utc>>> {
    static D: OnceLock<Mutex<HashMap<i64, DateTime<Utc>>>> = OnceLock::new();
    D.get_or_init(Default::default)
}

/// Arms the deadline of `monitor`'s next beat, due `after` from now; `None` clears it (loop stopped).
pub(crate) fn set_deadline(monitor: &Monitor, after: Option<StdDuration>) {
    if let Ok(mut map) = deadlines().lock() {
        match after.map(|a| a + check_guard(monitor) + StdDuration::from_secs(300)) {
            Some(d) => {
                let at = chrono::Duration::from_std(d).ok().map(|d| Utc::now() + d);
                map.insert(monitor.id, at.unwrap_or(DateTime::<Utc>::MAX_UTC));
            }
            None => {
                map.remove(&monitor.id);
            }
        }
    }
}

pub(crate) fn clear_deadline(monitor_id: i64) {
    if let Ok(mut map) = deadlines().lock() {
        map.remove(&monitor_id);
    }
}

/// Seconds the most overdue running monitor loop is past its deadline (negative: none is);
/// `None` when no monitor loop runs.
pub(crate) fn most_overdue_secs(now: DateTime<Utc>) -> Option<i64> {
    let map = deadlines().lock().ok()?;
    map.values().map(|t| (now - *t).num_seconds()).max()
}

fn next_beat(monitor_id: i64) -> Option<DateTime<Utc>> {
    next_beats().lock().ok()?.get(&monitor_id).copied()
}

/// Result of `process_push`.
#[derive(Debug, Clone, PartialEq)]
pub enum PushOutcome {
    /// The beat was stored (and broadcast).
    Stored(Heartbeat),
    /// Same status as the previous beat inside the current interval: upstream answers
    /// `{ok: true, msg: "ping was not saved"}`.
    NotSaved,
}

/// Upstream `determineStatus` of the push route. `explicit_down` = the request said `status=down`.
fn push_status(
    status: Status,
    prev: Option<&Heartbeat>,
    max_retries: i32,
    upside_down: bool,
    explicit_down: bool,
) -> (Status, i32) {
    use Status::{Down, Pending, Up};
    let status = if upside_down { flip(status) } else { status };
    if explicit_down && status == Down {
        return (Down, 0);
    }
    match prev {
        Some(p) if p.status == Up && status == Down => {
            if max_retries > 0 && p.retries < max_retries {
                (Pending, p.retries + 1)
            } else {
                (Down, 0)
            }
        }
        Some(p) if p.status == Pending && status == Down && p.retries < max_retries => {
            (Pending, p.retries + 1)
        }
        Some(p) if status == Down => (Down, p.retries + 1),
        Some(_) => (status, 0),
        None if status == Down && max_retries > 0 => (Pending, 1),
        None => (status, 0),
    }
}

/// `process_push_with` where every `Down` counts as an explicit `status=down` (no retries).
pub async fn process_push(
    state: &AppState,
    monitor_id: i64,
    status: Status,
    msg: String,
    ping: Option<f64>,
) -> anyhow::Result<PushOutcome> {
    let explicit_down = status == Status::Down;
    process_push_with(state, monitor_id, status, explicit_down, msg, ping).await
}

/// Push beat for `/api/push/:token` (upstream api-router push handler). `status` is `Up` for
/// `status=up` (the default) and `Down` for anything else; `explicit_down` is true only for a
/// literal `status=down`, which skips retries (`status=foo` is DOWN with retries, as upstream).
/// Errors with "Monitor not found or not active." for inactive monitors.
pub async fn process_push_with(
    state: &AppState,
    monitor_id: i64,
    status: Status,
    explicit_down: bool,
    msg: String,
    ping: Option<f64>,
) -> anyhow::Result<PushOutcome> {
    let db = &state.db;
    let monitor = match load_monitor(db, monitor_id).await? {
        Some(m) if m.active => m,
        _ => anyhow::bail!("Monitor not found or not active."),
    };
    let prev = latest_heartbeat(db, monitor.id).await?;
    let first = prev.is_none();
    let now = Utc::now();
    let mut bean = Heartbeat {
        monitor_id: monitor.id,
        time: now,
        ping,
        msg,
        down_count: prev.as_ref().map_or(0, |p| p.down_count),
        duration: prev.as_ref().map_or(0, |p| {
            i32::try_from((now - p.time).num_seconds()).unwrap_or(i32::MAX)
        }),
        ..Default::default()
    };
    if crate::maintenance::is_under_maintenance(db, monitor.id).await? {
        // Upstream sets a local `msg` here but keeps the pushed message on the beat.
        bean.status = Status::Maintenance;
    } else {
        (bean.status, bean.retries) = push_status(
            status,
            prev.as_ref(),
            monitor.max_retries,
            monitor.upside_down,
            explicit_down,
        );
    }
    // Same status inside the current interval of the monitor's loop: not saved.
    if let (Some(p), Some(next)) = (&prev, next_beat(monitor.id))
        && bean.status == p.status
        && now < next
        && p.time >= next - chrono::Duration::seconds(i64::from(monitor.interval))
    {
        return Ok(PushOutcome::NotSaved);
    }
    let prev_status = prev.as_ref().map(|p| p.status);
    bean.important = is_important_beat(first, prev_status, bean.status);
    let mut notify = None;
    if is_important_for_notification(first, prev_status, bean.status) {
        bean.down_count = 0;
        notify = Some(bean.clone());
    } else if bean.status == Status::Down && monitor.resend_interval > 0 {
        bean.down_count += 1;
        if bean.down_count >= monitor.resend_interval {
            notify = Some(bean.clone());
            bean.down_count = 0;
        }
    }
    let flap = apply_flap(&state.db, monitor.id, &bean, &mut notify).await;
    // Stored first, so a failed store cannot send the same change twice; sent detached, so the
    // caller's per-monitor push lock is not held while providers answer.
    store(state, &mut bean).await?;
    if let Some(on) = flap {
        set_flapping(monitor.id, on);
    }
    if let Some(mut n) = notify {
        n.id = bean.id;
        drop(spawn_notification(state, first, &monitor, n));
    }
    escalate(state, &monitor, &bean);
    emit(state, &bean).await;
    Ok(PushOutcome::Stored(bean))
}

/// One beat. Returns the delay until the next one.
pub async fn beat_once(
    state: &AppState,
    monitor: &Monitor,
    ls: &mut LoopState,
) -> anyhow::Result<StdDuration> {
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
        status: if monitor.upside_down {
            flip(Status::Down)
        } else {
            Status::Down
        },
        down_count: ls.prev.as_ref().map_or(0, |p| p.down_count),
        duration: ls.prev.as_ref().map_or(0, |p| {
            i32::try_from(((now - p.time).num_milliseconds() + 500).div_euclid(1000))
                .unwrap_or(i32::MAX)
        }),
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
                return Ok(StdDuration::from_millis(
                    u64::try_from((interval * 1000 - elapsed).max(1)).unwrap_or(1),
                ));
            }
            Ok(r) => {
                bean.status = r.status;
                bean.msg = r.msg;
                bean.ping = r.ping;
                bean.response = saved_response(&monitor.config, r.response, true);
                tls = r.tls;
                if monitor.upside_down {
                    bean.status = flip(bean.status);
                    if bean.status == Status::Down {
                        bean.msg = "Flip UP to DOWN".into();
                    }
                }
                // A custom DOWN status (manual type) keeps its message and skips retries, as upstream.
                if monitor.upside_down && bean.status == Status::Down {
                    Err(bean.msg.clone())
                } else {
                    Ok(())
                }
            }
            Err(failed) => {
                if is_push && first {
                    bean.duration = monitor.interval;
                }
                bean.response = saved_response(&monitor.config, failed.response, false);
                // TLS info seen before the failure keeps certificate data current while DOWN.
                tls = failed.tls.map(|t| *t);
                Err(failed.msg)
            }
        }
    };

    match outcome {
        Ok(()) => ls.retries = 0,
        Err(msg) => {
            bean.msg = msg;
            let json_query_no_retry = monitor.kind == "json-query"
                && monitor
                    .config
                    .get("retryOnlyOnStatusCodeFailure")
                    .and_then(Value::as_bool)
                    == Some(true);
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

    // Decided here, sent once the beat is stored (see below).
    let mut notify = None;
    if is_important_beat(first, prev_status, bean.status) {
        bean.important = true;
        if is_important_for_notification(first, prev_status, bean.status) {
            notify = Some(bean.clone());
        }
        bean.down_count = 0;
    } else if bean.status == Status::Down && monitor.resend_interval > 0 {
        bean.down_count += 1;
        if bean.down_count >= monitor.resend_interval {
            notify = Some(bean.clone());
            bean.down_count = 0;
        }
    }
    if notify.is_none() {
        notify = early_notice(&monitor, prev_status, &bean, &mut ls.slow);
    } else {
        // A status change starts over: the next slow UP is news again.
        ls.slow = false;
    }

    if bean.status == Status::Pending && monitor.retry_interval > 0 {
        interval = i64::from(monitor.retry_interval);
    }

    let flap = apply_flap(db, monitor.id, &bean, &mut notify).await;
    store(state, &mut bean).await?;
    if let Some(on) = flap {
        set_flapping(monitor.id, on);
    }
    // Stored first: a failed store or an aborted task cannot resend this change next beat. The send
    // runs in its own task (an abort cannot cut it off) but is awaited to keep notifications in order.
    if let Some(mut n) = notify {
        n.id = bean.id;
        if let Err(e) = spawn_notification(state, first, &monitor, n).await {
            tracing::error!("monitor {}: notification task failed: {e}", monitor.id);
        }
    }
    escalate(state, &monitor, &bean);
    // After the DOWN/UP notification and off the beat path: a slow RDAP server must not delay either.
    if bean.status != Status::Maintenance {
        crate::domain_expiry::spawn(state, &monitor);
    }
    // From here on the beat is stored: later failures must not leave ls.prev stale.
    let hour = crate::uptime::Period::Hour.key(now);
    if ls.last_prune_hour != Some(hour) {
        match crate::uptime::prune(db, monitor.id, now).await {
            Ok(()) => ls.last_prune_hour = Some(hour),
            Err(e) => tracing::warn!("monitor {}: pruning stats failed: {e:#}", monitor.id),
        }
    }
    emit(state, &bean).await;
    match bean.status {
        Status::Up => tracing::debug!(
            "Monitor #{} '{}': Successful Response: {:?} ms",
            monitor.id,
            monitor.name,
            bean.ping
        ),
        status => {
            let line = match status {
                Status::Pending => format!(
                    "Monitor #{} '{}': Pending: {} | Max retries: {} | Retry: {} | Retry Interval: {} seconds | Type: {}",
                    monitor.id,
                    monitor.name,
                    bean.msg,
                    monitor.max_retries,
                    ls.retries,
                    interval,
                    monitor.kind
                ),
                Status::Maintenance => format!(
                    "Monitor #{} '{}': Under Maintenance | Type: {}",
                    monitor.id, monitor.name, monitor.kind
                ),
                _ => format!(
                    "Monitor #{} '{}': Failing: {} | Interval: {} seconds | Type: {} | Down Count: {} | Resend Interval: {}",
                    monitor.id,
                    monitor.name,
                    bean.msg,
                    interval,
                    monitor.kind,
                    bean.down_count,
                    monitor.resend_interval
                ),
            };
            // A warning when the state changes; repeats of the same state only at debug level, so
            // thousands of failing monitors do not flood the log every interval.
            if bean.important {
                tracing::warn!("{line}");
            } else {
                tracing::debug!("{line}");
            }
        }
    }

    let time = bean.time;
    ls.prev = Some(bean);
    let elapsed = (Utc::now() - time).num_milliseconds();
    Ok(StdDuration::from_millis(
        u64::try_from((interval * 1000 - elapsed).max(1)).unwrap_or(1),
    ))
}

#[cfg(test)]
mod tests {
    //! The upstream truth tables of isImportantBeat / isImportantForNotification.
    use super::*;

    #[test]
    fn active_hours_include_start_exclude_end_and_wrap_midnight() {
        let at = |h: u32, m: u32| chrono::NaiveTime::from_hms_opt(h, m, 0).unwrap_or_default();
        let ch = |from: &str, to: &str| Notification {
            config: serde_json::from_value(serde_json::json!({"activeFrom": from, "activeTo": to}))
                .unwrap_or_default(),
            ..Default::default()
        };
        let mon = Monitor::default();
        let day = ch("08:00", "18:00");
        assert!(channel_allows(&day, &mon, at(8, 0)));
        assert!(!channel_allows(&day, &mon, at(18, 0)));
        assert!(!channel_allows(&day, &mon, at(3, 0)));
        let night = ch("22:00", "06:00");
        assert!(
            channel_allows(&night, &mon, at(23, 30)) && channel_allows(&night, &mon, at(5, 59))
        );
        assert!(!channel_allows(&night, &mon, at(12, 0)));
        assert!(
            channel_allows(&ch("", ""), &mon, at(12, 0)),
            "no hours: always"
        );
        assert!(
            channel_allows(&ch("00:00", "00:00"), &mon, at(12, 0)),
            "equal hours: always"
        );
    }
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
    fn early_notices_are_opt_in() {
        let beat = |status, ping| Heartbeat {
            status,
            ping: Some(ping),
            ..Default::default()
        };
        let mut m = Monitor::default();
        let mut slow = false;
        assert!(early_notice(&m, Some(Up), &beat(Pending, 1.0), &mut slow).is_none());
        assert!(early_notice(&m, Some(Up), &beat(Up, 5000.0), &mut slow).is_none());
        m.config
            .insert("notifyPending".into(), serde_json::json!(true));
        m.config
            .insert("slowResponseMs".into(), serde_json::json!(800));
        assert!(early_notice(&m, Some(Up), &beat(Pending, 1.0), &mut slow).is_some());
        assert!(early_notice(&m, Some(Pending), &beat(Pending, 1.0), &mut slow).is_none());
        let n = early_notice(&m, Some(Up), &beat(Up, 950.0), &mut slow).expect("slow");
        assert!(n.notice == Some("slow") && slow, "{}", n.msg);
        assert!(
            early_notice(&m, Some(Up), &beat(Up, 990.0), &mut slow).is_none(),
            "once per episode"
        );
        let n = early_notice(&m, Some(Up), &beat(Up, 120.0), &mut slow).expect("fast");
        assert!(n.notice == Some("fast") && !slow);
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
                assert_eq!(
                    is_important_beat(false, Some(p), c),
                    important.contains(&(p, c)),
                    "{p:?} -> {c:?}"
                );
            }
        }
    }

    #[test]
    fn important_for_notification_table() {
        let important = [(Up, Down), (Pending, Down), (Down, Up), (Maintenance, Down)];
        for p in ALL {
            for c in ALL {
                assert_eq!(
                    is_important_for_notification(false, Some(p), c),
                    important.contains(&(p, c)),
                    "{p:?} -> {c:?}"
                );
            }
        }
    }

    #[test]
    fn http_client_builds_for_every_proxy_protocol() {
        let monitor = Monitor {
            ignore_tls: true,
            timeout: 5.0,
            ..Default::default()
        };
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
    fn push_status_follows_determine_status() {
        let hb = |status, retries| Heartbeat {
            status,
            retries,
            ..Default::default()
        };
        assert_eq!(push_status(Down, None, 2, false, false), (Pending, 1));
        assert_eq!(push_status(Down, None, 0, false, false), (Down, 0));
        assert_eq!(push_status(Up, None, 2, false, false), (Up, 0));
        assert_eq!(
            push_status(Down, Some(&hb(Up, 0)), 2, false, false),
            (Pending, 1)
        );
        assert_eq!(
            push_status(Down, Some(&hb(Up, 0)), 0, false, false),
            (Down, 0)
        );
        assert_eq!(
            push_status(Down, Some(&hb(Pending, 1)), 2, false, false),
            (Pending, 2)
        );
        assert_eq!(
            push_status(Down, Some(&hb(Pending, 2)), 2, false, false),
            (Down, 3)
        );
        assert_eq!(
            push_status(Up, Some(&hb(Down, 3)), 2, false, false),
            (Up, 0)
        );
        assert_eq!(
            push_status(Down, Some(&hb(Up, 0)), 2, false, true),
            (Down, 0),
            "explicit down skips retries"
        );
        assert_eq!(
            push_status(Up, Some(&hb(Up, 0)), 0, true, false),
            (Down, 0),
            "upside down"
        );
    }

    #[test]
    fn conditions_failure_messages_per_type() {
        let mut r = CheckResult {
            msg: "Records: a | b".into(),
            ..Default::default()
        };
        r.vars.insert("result".into(), serde_json::json!("42"));
        r.vars.insert("topic".into(), serde_json::json!("t"));
        r.vars.insert("message".into(), serde_json::json!("m"));
        assert_eq!(
            conditions_failed_msg("mysql", &r),
            "Query result did not meet the specified conditions (42)"
        );
        assert_eq!(
            conditions_failed_msg("sqlserver", &r),
            "Query result did not meet the specified conditions (42)"
        );
        assert_eq!(
            conditions_failed_msg("oracledb", &r),
            "Query result did not meet the specified conditions (42)"
        );
        assert_eq!(
            conditions_failed_msg("mqtt", &r),
            "Conditions not met - Topic: t; Message: m"
        );
        assert_eq!(conditions_failed_msg("dns", &r), "Records: a | b");
    }

    #[test]
    fn guard_never_fires_before_the_type_does() {
        let guard = |timeout: f64, interval: i32| {
            check_guard(&Monitor {
                timeout,
                interval,
                ..Default::default()
            })
            .as_secs_f64()
        };
        for (timeout, interval) in [(1.0, 20), (48.0, 60), (1.0, 3600), (300.0, 20), (16.0, 20)] {
            let g = guard(timeout, interval);
            let by_interval = f64::from(interval) * 0.8;
            // kafka-producer, mqtt, docker: 80% of the interval; real-browser: twice (tab + navigation).
            assert!(g > by_interval * 2.0, "{timeout}/{interval}: {g}");
            // rabbitmq: timeout + 10; ping: max(timeout, 60) + 5; gamedig: up to 60 per step.
            assert!(g > timeout + 10.0 && g > timeout.max(60.0) + 5.0, "{g}");
        }
        // The default kafka-producer (timeout 1 s... interval 60 s) used to be cut at 3 s.
        assert!(guard(1.0, 60) >= 48.0);
    }

    #[test]
    fn conditions_given_as_json_text_are_parsed() {
        let arr = serde_json::json!([{"type": "expression"}]);
        assert_eq!(conditions_value(&arr), arr);
        assert_eq!(conditions_value(&Value::String(arr.to_string())), arr);
        assert_eq!(
            conditions_value(&Value::String("not json".into())),
            Value::Null
        );
        assert_eq!(conditions_value(&Value::Null), Value::Null);
    }

    #[test]
    fn saved_response_follows_upstream_switches_and_limit() {
        let cfg = |v: Value| match v {
            Value::Object(m) => m,
            _ => JsonMap::new(),
        };
        let body = || Some("häßlich body".to_string());
        let none = cfg(serde_json::json!({}));
        // Defaults: errors are saved, successes are not.
        assert_eq!(saved_response(&none, body(), false), body());
        assert_eq!(saved_response(&none, body(), true), None);
        let both = cfg(serde_json::json!({"saveResponse": true}));
        assert_eq!(saved_response(&both, body(), true), body());
        // Upstream saves a success body only while saveErrorResponse is on too.
        let off = cfg(serde_json::json!({"saveResponse": true, "saveErrorResponse": false}));
        assert_eq!(saved_response(&off, body(), true), None);
        assert_eq!(saved_response(&off, body(), false), None);
        assert_eq!(saved_response(&none, None, false), None);
        // Cut by characters, not bytes.
        let short = cfg(serde_json::json!({"responseMaxLength": 3}));
        assert_eq!(
            saved_response(&short, body(), false).as_deref(),
            Some("häß... (truncated)")
        );
        let exact = cfg(serde_json::json!({"responseMaxLength": 12}));
        assert_eq!(saved_response(&exact, body(), false), body());
        let zero = cfg(serde_json::json!({"responseMaxLength": 0}));
        assert_eq!(
            saved_response(&zero, body(), false).as_deref(),
            Some("... (truncated)")
        );
        assert_eq!(
            saved_response(&zero, Some(String::new()), false).as_deref(),
            Some("")
        );
        let long = "x".repeat(2000);
        assert_eq!(
            saved_response(&none, Some(long), false).map(|s| s.len()),
            Some(1024 + "... (truncated)".len())
        );
    }

    #[test]
    fn flip_status() {
        assert_eq!(flip(Up), Down);
        assert_eq!(flip(Down), Up);
        assert_eq!(flip(Pending), Pending);
        assert_eq!(flip(Maintenance), Maintenance);
    }
}
