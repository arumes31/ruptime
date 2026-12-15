//! Default alert e-mail: an Outlook-safe HTML layout (600 px nested tables, inline styles) with a
//! plain-text twin, built from the notification context. Custom subject/body templates bypass it.
use chrono::{DateTime, Utc};
use ruptime_plugin::NotifyContext;
use ruptime_plugin::notify_util::redact_url;
use ruptime_plugin::ruptime_core::{Heartbeat, Monitor, Status};
use serde_json::{Value, json};

/// A rendered alert.
pub struct Mail {
    pub subject: String,
    pub html: String,
    pub text: String,
    /// Sent with high importance (down, still down, flapping, expiry within a week).
    pub important: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Down,
    Up,
    Pending,
    Maintenance,
    /// A resend while the monitor stays down.
    Reminder,
    Flapping,
    Stable,
    /// Response time above the monitor's limit, and back under it.
    Slow,
    Fast,
    /// A maintenance window with notices on: about to start, over.
    MaintStart,
    MaintEnd,
    Cert,
    Domain,
    Test,
    Info,
}

pub fn kind(ctx: &NotifyContext) -> Kind {
    match ctx.details.get("kind").and_then(Value::as_str) {
        Some("cert") => return Kind::Cert,
        Some("domain") => return Kind::Domain,
        Some("maintenance-start") => return Kind::MaintStart,
        Some("maintenance-end") => return Kind::MaintEnd,
        _ => {}
    }
    let Some(h) = &ctx.heartbeat else {
        return if ctx.msg.ends_with("Testing") {
            Kind::Test
        } else {
            Kind::Info
        };
    };
    match h.notice {
        Some("flapping") => return Kind::Flapping,
        Some("stable") => return Kind::Stable,
        Some("slow") => return Kind::Slow,
        Some("fast") => return Kind::Fast,
        _ => {}
    }
    match h.status {
        Status::Down if !h.important => Kind::Reminder,
        Status::Down => Kind::Down,
        Status::Up => Kind::Up,
        Status::Pending => Kind::Pending,
        Status::Maintenance => Kind::Maintenance,
    }
}

/// (banner colour, text colour on it, status word, icon).
fn look(k: Kind, days: Option<i64>) -> (&'static str, &'static str, &'static str, &'static str) {
    const RED: &str = "#dc3545";
    const GREEN: &str = "#0b7a2a";
    const AMBER: &str = "#f8a306";
    match k {
        Kind::Down => (RED, "#ffffff", "DOWN", "&#10006;"),
        Kind::Reminder => (RED, "#ffffff", "STILL DOWN", "&#10006;"),
        Kind::Up => (GREEN, "#ffffff", "UP", "&#10004;"),
        Kind::Stable => (GREEN, "#ffffff", "STABLE", "&#10004;"),
        Kind::Pending => (AMBER, "#2b1d00", "PENDING", "!"),
        Kind::Flapping => (AMBER, "#2b1d00", "FLAPPING", "&#8645;"),
        Kind::Slow => (AMBER, "#2b1d00", "SLOW", "&#9203;"),
        Kind::Fast => (GREEN, "#ffffff", "NORMAL", "&#10004;"),
        Kind::MaintStart => ("#1747f5", "#ffffff", "MAINTENANCE", "&#9881;"),
        Kind::MaintEnd => (GREEN, "#ffffff", "MAINTENANCE OVER", "&#10004;"),
        Kind::Maintenance => ("#1747f5", "#ffffff", "MAINTENANCE", "&#9881;"),
        Kind::Cert | Kind::Domain if days.is_some_and(|d| d <= 7) => {
            (RED, "#ffffff", "EXPIRES", "!")
        }
        Kind::Cert | Kind::Domain => (AMBER, "#2b1d00", "EXPIRES", "!"),
        Kind::Test => (GREEN, "#ffffff", "TEST", "&#10004;"),
        Kind::Info => ("#6c757d", "#ffffff", "INFO", "i"),
    }
}

pub fn esc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// "45 s", "3 min", "1 h 5 min", "2 d 3 h".
pub fn fmt_duration(secs: i64) -> String {
    let s = secs.max(0);
    match s {
        0..60 => format!("{s} s"),
        60..3600 => format!("{} min", s / 60),
        3600..86400 => match (s % 3600) / 60 {
            0 => format!("{} h", s / 3600),
            m => format!("{} h {m} min", s / 3600),
        },
        _ => match (s % 86400) / 3600 {
            0 => format!("{} d", s / 86400),
            h => format!("{} d {h} h", s / 86400),
        },
    }
}

fn local(ctx: &NotifyContext, t: DateTime<Utc>) -> String {
    let tz: chrono_tz::Tz = ctx.timezone.parse().unwrap_or(chrono_tz::UTC);
    format!(
        "{} ({})",
        t.with_timezone(&tz).format("%Y-%m-%d %H:%M:%S"),
        tz.name()
    )
}

/// First `n` characters, with an ellipsis when cut.
fn cut(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// A short explanation and the first things to check for well-known errors.
pub fn hint(msg: &str) -> Option<(&'static str, &'static str)> {
    let m = msg.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| m.contains(w));
    if has(&[
        "too many connections",
        "too many clients",
        "remaining connection slots",
    ]) {
        Some((
            "The database is out of connections",
            "Every connection slot is taken. Look for a client that leaks connections, a pool sized larger than the server allows, or long-running queries holding slots.",
        ))
    } else if has(&[
        "password authentication failed",
        "access denied for user",
        "login failed for user",
        "authentication failed",
    ]) {
        Some((
            "The credentials were rejected",
            "The server refused the user name or password. Check whether the password was rotated, the user was locked, or the host is not allowed for this user.",
        ))
    } else if has(&["oomkilled", "exit code 137", "exited (137)"]) {
        Some((
            "Killed for running out of memory",
            "The container hit its memory limit and was stopped by the kernel (exit code 137). Raise the limit or look for a leak before restarting it.",
        ))
    } else if has(&[
        "enotfound",
        "eai_again",
        "nxdomain",
        "servfail",
        "failed to lookup address",
        "dns error",
        "no such host",
        "name or service not known",
    ]) {
        Some((
            "The name did not resolve",
            "The DNS lookup failed. Check that the record exists, that the domain has not expired, and that the resolver can reach the zone's name servers.",
        ))
    } else if has(&[
        "certificate",
        "cert_",
        "unknown issuer",
        "self-signed",
        "self signed",
        "handshake",
        "ssl",
        "tls",
    ]) {
        Some((
            "The secure connection failed",
            "The TLS check failed. After a renewal, check that the server sends the full chain with the intermediate; behind a proxy, check that its certificate matches the host name.",
        ))
    } else if has(&["timeout", "timed out", "etimedout", "deadline has elapsed"]) {
        Some((
            "No answer in time",
            "The server did not answer within the timeout. Look at its load, a firewall dropping packets, or a slow dependency; the response times below show the trend before it.",
        ))
    } else if has(&["econnrefused", "connection refused"]) {
        Some((
            "Nothing listens on this port",
            "The host answered but refused the connection: the service is stopped or crashed, listens on another port or address, or a firewall rejects it.",
        ))
    } else {
        None
    }
}

fn target(m: &Monitor) -> Option<String> {
    if let Some(u) = m
        .url
        .as_deref()
        .filter(|u| !u.is_empty() && *u != "https://")
    {
        return Some(redact_url(u));
    }
    let host = m.hostname.as_deref().filter(|h| !h.is_empty())?;
    Some(match m.port {
        Some(p) if p > 0 => format!("{host}:{p}"),
        _ => host.to_string(),
    })
}

/// Host and database of a connection string, without credentials.
fn db_server(conn: &str) -> String {
    match url::Url::parse(conn) {
        Ok(u) if u.host_str().is_some() => {
            let host = u.host_str().unwrap_or_default();
            let port = u.port().map(|p| format!(":{p}")).unwrap_or_default();
            let db = u.path().trim_start_matches('/');
            if db.is_empty() {
                format!("{host}{port}")
            } else {
                format!("{host}{port} / {db}")
            }
        }
        // Multi-host URLs do not parse: drop everything up to the last '@' after the scheme.
        _ if conn.contains("://") => {
            let (scheme, rest) = conn.split_once("://").unwrap_or_default();
            let rest = rest.rsplit_once('@').map_or(rest, |(_, r)| r);
            format!(
                "{scheme}://{}",
                rest.split(['?', ';']).next().unwrap_or_default()
            )
        }
        _ => conn
            .split(';')
            .filter(|p| {
                let k = p.trim().to_lowercase().replace([' ', '_'], "");
                !["password", "pwd", "user", "uid"]
                    .iter()
                    .any(|s| k.starts_with(s))
            })
            .collect::<Vec<_>>()
            .join(";"),
    }
}

fn cfg<'a>(m: &'a Monitor, key: &str) -> Option<&'a str> {
    m.config
        .get(key)
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
}

/// Monitor-type specific rows: what was expected and what was found.
fn type_rows(m: &Monitor, h: &Heartbeat) -> Vec<(String, String)> {
    let mut rows = Vec::new();
    match m.kind.as_str() {
        "keyword" | "grpc-keyword" => {
            if let Some(k) = cfg(m, "keyword") {
                let invert = m.config.get("invertKeyword").and_then(Value::as_bool) == Some(true);
                let expected = if invert {
                    format!("\"{k}\" absent")
                } else {
                    format!("\"{k}\" present")
                };
                rows.push(("Expected".into(), expected));
            }
            if let Some(found) = h
                .msg
                .find(" in [")
                .map(|a| &h.msg[a + 5..])
                .and_then(|r| r.rfind(']').map(|b| &r[..b]))
            {
                rows.push(("Found".into(), cut(found, 300)));
            }
        }
        "json-query" => {
            if let Some(path) = cfg(m, "jsonPath") {
                let op = cfg(m, "jsonPathOperator").unwrap_or("==");
                let want = cfg(m, "expectedValue").unwrap_or_default();
                rows.push(("Expected".into(), format!("{path} {op} {want}")));
            }
        }
        "dns" => {
            if let Some(t) = cfg(m, "dns_resolve_type") {
                rows.push(("Record type".into(), t.into()));
            }
            if let Some(s) = cfg(m, "dns_resolve_server") {
                rows.push(("Resolver".into(), s.into()));
            }
            if let Some(c) = m
                .config
                .get("conditions")
                .filter(|c| c.as_array().is_some_and(|a| !a.is_empty()))
            {
                rows.push(("Expected".into(), cut(&conditions_text(c), 300)));
            }
            rows.push(("Resolved".into(), cut(&h.msg, 300)));
        }
        "docker" => {
            if let Some(c) = cfg(m, "docker_container") {
                rows.push(("Container".into(), c.into()));
            }
            rows.push(("State".into(), cut(&h.msg, 300)));
        }
        "postgres" | "mysql" | "sqlserver" | "mongodb" | "redis" | "oracledb" => {
            if let Some(c) = cfg(m, "databaseConnectionString") {
                rows.push(("Server".into(), db_server(c)));
            }
        }
        _ => {}
    }
    if let Some(body) = h
        .response
        .as_deref()
        .filter(|b| !b.is_empty() && h.status != Status::Up)
    {
        rows.push(("Response".into(), cut(body, 300)));
    }
    rows
}

/// Condition list as "variable operator value", joined by and/or.
fn conditions_text(c: &Value) -> String {
    c.as_array()
        .map(|a| {
            a.iter()
                .map(|x| {
                    let s = |k: &str| x.get(k).and_then(Value::as_str).unwrap_or_default();
                    let base = format!("{} {} {}", s("variable"), s("operator"), s("value"));
                    match s("andOr") {
                        "" => base,
                        j => format!("{j} {base}"),
                    }
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default()
}

/// Recent beats from `details.recent`: (time, ping, status), oldest first.
fn recent(ctx: &NotifyContext) -> Vec<(i64, Option<f64>, Status)> {
    ctx.details
        .get("recent")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|r| {
                    let ts = r.get(0)?.as_i64()?;
                    let st = Status::try_from(i16::try_from(r.get(2)?.as_i64()?).ok()?).ok()?;
                    Some((ts, r.get(1).and_then(Value::as_f64), st))
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Response-time bars of the recent beats, built from table cells so every client draws them.
fn sparkline(beats: &[(i64, Option<f64>, Status)]) -> Option<String> {
    if beats.len() < 2 {
        return None;
    }
    let max = beats.iter().filter_map(|b| b.1).fold(0.0, f64::max);
    let cells: String = beats
        .iter()
        .map(|(_, ping, st)| {
            let (h, color) = match st {
                Status::Down => (40, "#dc3545"),
                Status::Pending => (40, "#f8a306"),
                Status::Maintenance => (40, "#1747f5"),
                Status::Up => (
                    ping.filter(|_| max > 0.0).map_or(4, |p| ((p / max) * 32.0).round().max(2.0) as u32),
                    "#0b7a2a",
                ),
            };
            format!(
                r##"<td valign="bottom" style="padding:0 1px"><table role="presentation" cellpadding="0" cellspacing="0" border="0"><tr><td height="{h}" width="6" bgcolor="{color}" style="height:{h}px;width:6px;background:{color};font-size:0;line-height:0">&nbsp;</td></tr></table></td>"##
            )
        })
        .collect();
    let pings: Vec<f64> = beats.iter().filter_map(|b| b.1).collect();
    let range = match (
        pings.iter().copied().reduce(f64::min),
        pings.iter().copied().reduce(f64::max),
    ) {
        (Some(lo), Some(hi)) => format!(", {lo:.0}–{hi:.0} ms"),
        _ => String::new(),
    };
    Some(format!(
        r##"<p style="margin:16px 0 4px;font-size:12px;color:#6c757d">Last {} checks{range}</p><table role="presentation" cellpadding="0" cellspacing="0" border="0" height="42"><tr>{cells}</tr></table>"##,
        beats.len()
    ))
}

/// A bar of days left (full at 90 days): amber from 14 days, red from 7.
fn gauge(days: i64) -> String {
    let pct = ((days.clamp(0, 90) as f64 / 90.0) * 100.0).round().max(2.0) as u32;
    let color = match days {
        ..=7 => "#dc3545",
        8..=14 => "#f8a306",
        _ => "#0b7a2a",
    };
    format!(
        r##"<table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" style="margin:6px 0 2px"><tr><td width="{pct}%" height="8" bgcolor="{color}" style="background:{color};height:8px;font-size:0;line-height:0">&nbsp;</td><td height="8" bgcolor="#e9ecef" style="background:#e9ecef;height:8px;font-size:0;line-height:0">&nbsp;</td></tr></table>"##
    )
}

fn button(href: &str, label: &str, primary: bool) -> String {
    let (bg, fg, border) = if primary {
        ("#0b7a2a", "#ffffff", "#0b7a2a")
    } else {
        ("#ffffff", "#212529", "#ced4da")
    };
    format!(
        r##"<td style="padding:0 8px 8px 0"><a href="{}" style="display:inline-block;padding:10px 16px;border:1px solid {border};border-radius:6px;background:{bg};color:{fg};font-weight:600;text-decoration:none;font-size:14px">{}</a></td>"##,
        esc(href),
        esc(label)
    )
}

/// Subject per the `subjectFormat` setting: "" keeps the upstream message as the subject.
pub fn subject(ctx: &NotifyContext, k: Kind, format: &str, prefix: &str) -> String {
    let (_, _, word, _) = look(k, None);
    let name = ctx
        .monitor
        .as_ref()
        .map(|m| m.name.as_str())
        .or_else(|| ctx.details.get("monitorName").and_then(Value::as_str));
    let short = ctx
        .heartbeat
        .as_ref()
        .map(|h| cut(h.msg.lines().next().unwrap_or_default(), 80));
    let s = match (format, name) {
        ("status", Some(n)) => {
            match short.filter(|s| !s.is_empty() && !matches!(k, Kind::Up | Kind::Stable)) {
                Some(e) => format!("[{word}] {n} · {e}"),
                None => format!("[{word}] {n}"),
            }
        }
        ("name", Some(n)) => format!("{n}: {word}"),
        _ => ctx.msg.clone(),
    };
    let s = match prefix.trim() {
        "" => s,
        p => format!("{p} {s}"),
    };
    // One header line: no CR, LF or other control characters from names or messages.
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// After an outage of 30 minutes or more: a link to the first status page's editor with an incident
/// draft (the admin reviews it before anything is published).
fn writeup_link(ctx: &NotifyContext, k: Kind, name: &str) -> Option<(String, String, bool)> {
    let h = ctx.heartbeat.as_ref().filter(|_| k == Kind::Up)?;
    let start = ctx
        .last_down_time
        .filter(|s| (h.time - *s).num_minutes() >= 30)?;
    let page = ctx
        .details
        .get("statusPages")?
        .as_array()?
        .first()?
        .get("url")?
        .as_str()?;
    let mut content = format!(
        "{name} was down from {} to {} ({}).",
        local(ctx, start),
        local(ctx, h.time),
        fmt_duration((h.time - start).num_seconds())
    );
    if let Some(e) = ctx
        .details
        .get("firstError")
        .and_then(Value::as_str)
        .filter(|e| !e.is_empty())
    {
        content.push_str(&format!("\n\nFirst error: {}", cut(e, 300)));
    }
    let query = url::form_urlencoded::Serializer::new(String::new())
        .append_pair("writeupTitle", &format!("{name} outage"))
        .append_pair("writeupContent", &content)
        .finish();
    Some((
        format!("{}/edit?{query}", page.trim_end_matches('/')),
        "Write up this outage".into(),
        false,
    ))
}

/// The default mail for `ctx` (a test send renders a sample alert).
pub fn render(ctx: &NotifyContext, subject_format: &str, prefix: &str) -> Mail {
    let k = kind(ctx);
    if k == Kind::Test {
        let sample = sample(ctx);
        let mut m = render(&sample, subject_format, prefix);
        m.subject = format!("[Test] {}", m.subject);
        m.important = false;
        let note = r##"<p style="margin:0 0 12px;padding:8px 12px;background:#e8f8ee;border-radius:6px;font-size:13px">This is a test message with sample data. Real alerts look like this.</p>"##;
        m.html = m.html.replacen("<!--note-->", note, 1);
        m.text = format!(
            "This is a test message with sample data. Real alerts look like this.\n\n{}",
            m.text
        );
        return m;
    }
    let days = ctx.details.get("days").and_then(Value::as_i64);
    let (bg, fg, word, icon) = look(k, days);
    let m = ctx.monitor.as_ref();
    let h = ctx.heartbeat.as_ref();
    let name = m
        .map(|m| m.name.clone())
        .or_else(|| {
            ctx.details
                .get("monitorName")
                .and_then(Value::as_str)
                .map(String::from)
        })
        .unwrap_or_default();
    let detail_str = |key: &str| {
        ctx.details
            .get(key)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let heading = match k {
        Kind::Down => format!("{name} is down"),
        Kind::Up => format!("{name} is up again"),
        Kind::Pending => format!("{name} is failing checks"),
        Kind::Maintenance => format!("{name} is in maintenance"),
        Kind::Reminder => format!("{name} is still down"),
        Kind::Flapping => format!("{name} keeps changing state"),
        Kind::Stable => format!("{name} is stable again"),
        Kind::Slow => format!("{name} answers slowly"),
        Kind::Fast => format!("{name} answers at normal speed again"),
        Kind::MaintStart => format!("Maintenance starts soon: {}", detail_str("title")),
        Kind::MaintEnd => format!("Maintenance is over: {}", detail_str("title")),
        Kind::Cert => format!(
            "A certificate of {name} expires in {} days",
            days.unwrap_or_default()
        ),
        Kind::Domain => format!(
            "{} expires in {} days",
            detail_str("domain"),
            days.unwrap_or_default()
        ),
        Kind::Test | Kind::Info => cut(&ctx.msg, 120),
    };

    let mut facts: Vec<(String, String)> = Vec::new();
    if let Some(t) = m.and_then(target) {
        facts.push(("Target".into(), t));
    }
    if let Some(h) = h {
        let label = if matches!(k, Kind::Up | Kind::Stable) {
            "Message"
        } else {
            "Error"
        };
        if !h.msg.is_empty() {
            facts.push((label.into(), cut(&h.msg, 500)));
        }
        if let Some(p) = h.ping.filter(|_| h.status == Status::Up) {
            facts.push(("Response time".into(), format!("{p:.0} ms")));
        }
        match (k, ctx.last_down_time) {
            (Kind::Up | Kind::Stable, Some(start)) if start < h.time => {
                facts.push((
                    "Outage".into(),
                    fmt_duration((h.time - start).num_seconds()),
                ));
                facts.push(("Down since".into(), local(ctx, start)));
                facts.push(("Up since".into(), local(ctx, h.time)));
                let first = detail_str("firstError");
                if !first.is_empty() {
                    facts.push(("First error".into(), cut(&first, 300)));
                }
            }
            (Kind::Down | Kind::Reminder, Some(start)) if start < h.time => {
                facts.push(("Down since".into(), local(ctx, start)));
                facts.push((
                    "Down for".into(),
                    fmt_duration((h.time - start).num_seconds()),
                ));
            }
            _ => facts.push(("Time".into(), local(ctx, h.time))),
        }
        if let Some(m) = m {
            facts.extend(type_rows(m, h));
        }
    }
    if matches!(k, Kind::MaintStart | Kind::MaintEnd) {
        for (label, key) in [("Starts", "start"), ("Ends", "end")] {
            if let Ok(t) = detail_str(key).parse::<DateTime<Utc>>() {
                facts.push((label.into(), local(ctx, t)));
            }
        }
        let monitors: Vec<&str> = ctx
            .details
            .get("monitors")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        if !monitors.is_empty() {
            facts.push(("Monitors".into(), cut(&monitors.join(", "), 500)));
        }
        let description = detail_str("description");
        if k == Kind::MaintStart && !description.trim().is_empty() {
            facts.push(("Details".into(), cut(&description, 500)));
        }
    }
    if k == Kind::Domain {
        if let Some(e) = ctx
            .details
            .get("expiresOn")
            .and_then(Value::as_str)
            .and_then(|e| e.parse::<DateTime<Utc>>().ok())
        {
            facts.push(("Expires on".into(), local(ctx, e)));
        }
        if let Some(t) = ctx.details.get("monitorTarget").and_then(Value::as_str) {
            facts.push(("Monitor".into(), format!("{name} ({})", redact_url(t))));
        }
    }
    if k == Kind::Cert
        && let Some(t) = ctx.details.get("monitorTarget").and_then(Value::as_str)
    {
        facts.push(("Target".into(), redact_url(t)));
    }

    let hint = h
        .filter(|_| {
            matches!(
                k,
                Kind::Down | Kind::Reminder | Kind::Pending | Kind::Flapping
            )
        })
        .and_then(|h| hint(&h.msg));
    let beats = recent(ctx);

    // Links: the monitor in ruptime, the target, the status pages that show it.
    let mut links: Vec<(String, String, bool)> = Vec::new();
    let base = ctx
        .base_url
        .as_deref()
        .filter(|b| !b.is_empty())
        .map(|b| b.trim_end_matches('/'));
    let monitor_id = m
        .map(|m| m.id)
        .or_else(|| ctx.details.get("monitorId").and_then(Value::as_i64));
    if let (Some(b), Some(id)) = (base, monitor_id) {
        links.push((
            format!("{b}/dashboard/{id}"),
            "Open in ruptime".into(),
            true,
        ));
    }
    if let Some(u) = m
        .and_then(|m| m.url.as_deref())
        // a real web address only: push monitors often keep the form's bare "https://"
        .filter(|u| {
            (u.starts_with("http://") || u.starts_with("https://"))
                && reqwest::Url::parse(u).is_ok_and(|u| u.host_str().is_some_and(|h| !h.is_empty()))
        })
    {
        links.push((redact_url(u), "Open target".into(), false));
    }
    for p in ctx
        .details
        .get("statusPages")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if let (Some(t), Some(u)) = (
            p.get("title").and_then(Value::as_str),
            p.get("url").and_then(Value::as_str),
        ) {
            links.push((u.to_string(), format!("Status page: {t}"), false));
        }
    }
    if let Some(l) = writeup_link(ctx, k, &name) {
        links.push(l);
    }
    if let Some(u) = ctx.details.get("pauseUrl").and_then(Value::as_str) {
        links.push((u.to_string(), "Pause or silence".into(), false));
    }

    // Only web links become buttons (status page URLs and the base URL come from settings).
    links.retain(|(u, _, _)| u.starts_with("http://") || u.starts_with("https://"));

    // Preheader: the line inbox lists show under the subject.
    let preheader = match (k, h) {
        (Kind::Up | Kind::Stable, Some(h)) => match ctx.last_down_time.filter(|s| *s < h.time) {
            Some(s) => format!(
                "Back up after {} of downtime.",
                fmt_duration((h.time - s).num_seconds())
            ),
            None => "Back up.".into(),
        },
        (
            Kind::Down | Kind::Reminder | Kind::Pending | Kind::Flapping | Kind::Slow | Kind::Fast,
            Some(h),
        ) => cut(h.msg.lines().next().unwrap_or_default(), 120),
        (Kind::Cert | Kind::Domain, _) => format!(
            "{} days left. Renew before it runs out.",
            days.unwrap_or_default()
        ),
        _ => cut(&ctx.msg, 120),
    };

    // HTML
    let mut body = String::new();
    body.push_str(&format!(
        r##"<h1 style="margin:0 0 12px;font-size:20px;line-height:1.3;color:#212529">{}</h1>"##,
        esc(&heading)
    ));
    if !facts.is_empty() {
        body.push_str(r##"<table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" style="font-size:14px;line-height:1.45">"##);
        for (label, value) in &facts {
            body.push_str(&format!(
                r##"<tr><td valign="top" width="130" style="padding:5px 12px 5px 0;color:#6c757d;white-space:nowrap">{}</td><td valign="top" style="padding:5px 0;color:#212529;word-break:break-word">{}</td></tr>"##,
                esc(label),
                esc(value)
            ));
        }
        body.push_str("</table>");
    }
    if k == Kind::Cert {
        for c in ctx
            .details
            .get("chain")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let s = |key: &str| c.get(key).and_then(Value::as_str).unwrap_or_default();
            let d = c.get("days").and_then(Value::as_i64).unwrap_or_default();
            body.push_str(&format!(
                r##"<table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" style="margin-top:10px;font-size:14px"><tr><td style="color:#212529"><strong>{}</strong> <span style="color:#6c757d">{}</span></td><td align="right" style="color:#212529;white-space:nowrap">{d} days</td></tr><tr><td colspan="2">{}</td></tr></table>"##,
                esc(s("cn")),
                esc(s("type")),
                gauge(d)
            ));
        }
    }
    if k == Kind::Domain {
        body.push_str(&gauge(days.unwrap_or_default()));
    }
    if let Some((title, text)) = hint {
        body.push_str(&format!(
            r##"<table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" style="margin-top:16px"><tr><td style="padding:12px 14px;background:#f8f9fa;border-left:4px solid {bg};font-size:14px;line-height:1.45;color:#212529"><strong>{}</strong><br>{}</td></tr></table>"##,
            esc(title),
            esc(text)
        ));
    }
    if let Some(s) = sparkline(&beats) {
        body.push_str(&s);
    }
    if !links.is_empty() {
        body.push_str(r##"<table role="presentation" cellpadding="0" cellspacing="0" border="0" style="margin-top:18px"><tr>"##);
        for (href, label, primary) in &links {
            body.push_str(&button(href, label, *primary));
        }
        body.push_str("</tr></table>");
    }
    let html = format!(
        r##"<!DOCTYPE html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="color-scheme" content="light"><title>{title}</title></head><body style="margin:0;padding:0;background:#f1f3f5"><div style="display:none;max-height:0;overflow:hidden;mso-hide:all">{pre}</div><table role="presentation" width="100%" cellpadding="0" cellspacing="0" border="0" bgcolor="#f1f3f5" style="background:#f1f3f5"><tr><td align="center" style="padding:24px 12px"><table role="presentation" width="600" cellpadding="0" cellspacing="0" border="0" style="width:100%;max-width:600px;background:#ffffff;border-radius:8px;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,Helvetica,Arial,sans-serif"><tr><td bgcolor="{bg}" style="background:{bg};color:{fg};padding:14px 24px;border-radius:8px 8px 0 0;font-size:14px;font-weight:700;letter-spacing:.04em">{icon}&nbsp; {word}</td></tr><tr><td style="padding:24px">{note}{body}</td></tr><tr><td style="padding:14px 24px;border-top:1px solid #e9ecef;font-size:12px;color:#6c757d">Sent by ruptime{tz}</td></tr></table></td></tr></table></body></html>"##,
        title = esc(&heading),
        pre = esc(&preheader),
        note = "<!--note-->",
        tz = if ctx.timezone.is_empty() {
            String::new()
        } else {
            format!(" · times in {}", esc(&ctx.timezone))
        },
    );

    // Plain-text twin.
    let mut text = format!("{word}: {heading}\n\n");
    for (label, value) in &facts {
        text.push_str(&format!("{label}: {value}\n"));
    }
    if k == Kind::Cert {
        for c in ctx
            .details
            .get("chain")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let s = |key: &str| c.get(key).and_then(Value::as_str).unwrap_or_default();
            let d = c.get("days").and_then(Value::as_i64).unwrap_or_default();
            text.push_str(&format!("{} ({}): {d} days\n", s("cn"), s("type")));
        }
    }
    if let Some((title, t)) = hint {
        text.push_str(&format!("\n{title}: {t}\n"));
    }
    if !links.is_empty() {
        text.push('\n');
        for (href, label, _) in &links {
            text.push_str(&format!("{label}: {href}\n"));
        }
    }

    Mail {
        subject: subject(ctx, k, subject_format, prefix),
        html,
        text,
        important: matches!(k, Kind::Down | Kind::Reminder | Kind::Flapping)
            || (matches!(k, Kind::Cert | Kind::Domain) && days.is_some_and(|d| d <= 7)),
    }
}

/// A down alert of an example HTTP monitor, for test sends.
fn sample(ctx: &NotifyContext) -> NotifyContext {
    let now = Utc::now();
    let monitor = Monitor {
        id: 0,
        name: "Example API".into(),
        kind: "http".into(),
        url: Some("https://api.example.com/health".into()),
        ..Default::default()
    };
    let beat = Heartbeat {
        status: Status::Down,
        msg: "connect ECONNREFUSED 10.0.0.5:443".into(),
        time: now,
        important: true,
        ..Default::default()
    };
    let start = now.timestamp() - 40 * 60;
    let recent: Vec<Value> = (0..40)
        .map(|i| {
            let down = i >= 37;
            json!([
                start + i * 60,
                if down {
                    Value::Null
                } else {
                    json!(120 + (i * 37) % 90)
                },
                if down { 0 } else { 1 }
            ])
        })
        .collect();
    NotifyContext {
        msg: format!("[{}] [🔴 Down] {}", monitor.name, beat.msg),
        monitor: Some(monitor),
        heartbeat: Some(beat),
        last_down_time: Some(now - chrono::Duration::minutes(3)),
        details: json!({ "recent": recent }),
        // The sample has no real monitor to link to.
        base_url: None,
        ..ctx.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(status: Status, important: bool, msg: &str) -> NotifyContext {
        let now = Utc::now();
        NotifyContext {
            msg: format!("[web <b>] [x] {msg}"),
            monitor: Some(Monitor {
                id: 7,
                name: "web <b>".into(),
                kind: "http".into(),
                url: Some("https://user:secret@example.com/health".into()),
                ..Default::default()
            }),
            heartbeat: Some(Heartbeat {
                status,
                important,
                msg: msg.into(),
                time: now,
                ping: Some(120.0),
                ..Default::default()
            }),
            base_url: Some("https://status.example.com/".into()),
            timezone: "Europe/Vienna".into(),
            last_down_time: Some(now - chrono::Duration::minutes(65)),
            details: json!({
                "recent": [[1, 100.0, 1], [2, 50.0, 1], [3, null, 0]],
                "firstError": "connect ECONNREFUSED",
                "statusPages": [{"title": "Shop", "url": "https://status.example.com/status/shop"}],
            }),
            ..Default::default()
        }
    }

    #[test]
    fn kinds() {
        assert_eq!(kind(&ctx(Status::Down, true, "x")), Kind::Down);
        assert_eq!(kind(&ctx(Status::Down, false, "x")), Kind::Reminder);
        assert_eq!(kind(&ctx(Status::Up, true, "x")), Kind::Up);
        // Message text (a push sender writes it) does not pick the layout; the engine's notice does.
        assert_eq!(
            kind(&ctx(Status::Down, true, "Stable again after flapping. ok")),
            Kind::Down
        );
        let notice = |n| {
            let mut c = ctx(Status::Down, true, "x");
            if let Some(h) = c.heartbeat.as_mut() {
                h.notice = Some(n);
            }
            kind(&c)
        };
        assert_eq!(notice("flapping"), Kind::Flapping);
        assert_eq!(notice("stable"), Kind::Stable);
        assert_eq!(notice("slow"), Kind::Slow);
        assert_eq!(notice("fast"), Kind::Fast);
        let mut c = ctx(Status::Up, true, "x");
        c.details = json!({"kind": "cert", "days": 5});
        assert_eq!(kind(&c), Kind::Cert);
        let t = NotifyContext {
            msg: "ruptime Testing".into(),
            ..Default::default()
        };
        assert_eq!(kind(&t), Kind::Test);
    }

    #[test]
    fn hints_and_durations() {
        assert_eq!(
            hint("getaddrinfo ENOTFOUND x.example.com").map(|h| h.0),
            Some("The name did not resolve")
        );
        assert_eq!(
            hint("connect ECONNREFUSED 10.0.0.5:443").map(|h| h.0),
            Some("Nothing listens on this port")
        );
        assert_eq!(
            hint("timeout of 48000ms exceeded").map(|h| h.0),
            Some("No answer in time")
        );
        assert_eq!(
            hint("certificate has expired").map(|h| h.0),
            Some("The secure connection failed")
        );
        assert_eq!(
            hint("FATAL: sorry, too many clients already").map(|h| h.0),
            Some("The database is out of connections")
        );
        assert_eq!(
            hint("container exited (137) OOMKilled").map(|h| h.0),
            Some("Killed for running out of memory")
        );
        assert_eq!(hint("200 - OK"), None);
        assert_eq!(fmt_duration(45), "45 s");
        assert_eq!(fmt_duration(3900), "1 h 5 min");
        assert_eq!(fmt_duration(2 * 86400 + 3 * 3600 + 5), "2 d 3 h");
        assert_eq!(
            db_server("postgres://u:p@db.example.com:5432/app"),
            "db.example.com:5432 / app"
        );
        assert_eq!(
            db_server("Server=db;Database=app;User Id=sa;Password=x"),
            "Server=db;Database=app"
        );
        assert_eq!(
            db_server("mongodb://u:p@h1:27017,h2:27017/db?authSource=admin"),
            "mongodb://h1:27017,h2:27017/db"
        );
        assert_eq!(db_server("Server=db;UID=sa;User_ID=x"), "Server=db");
    }

    #[test]
    fn bare_scheme_url_has_no_target_button() {
        let mut c = ctx(Status::Down, true, "x");
        if let Some(m) = c.monitor.as_mut() {
            m.url = Some("https://".into());
        }
        let m = render(&c, "", "");
        assert!(!m.html.contains("Open target") && !m.text.contains("Open target"));
        assert!(
            render(&ctx(Status::Down, true, "x"), "", "")
                .html
                .contains("Open target")
        );
    }

    #[test]
    fn down_mail() {
        let mut c = ctx(Status::Down, true, "x");
        c.details["pauseUrl"] = json!("https://status.example.com/pause/abc");
        assert!(
            render(&c, "", "")
                .text
                .contains("Pause or silence: https://status.example.com/pause/abc")
        );
        let m = render(
            &ctx(Status::Down, true, "connect ECONNREFUSED 10.0.0.5:443"),
            "",
            "",
        );
        assert!(m.important);
        assert_eq!(m.subject, "[web <b>] [x] connect ECONNREFUSED 10.0.0.5:443");
        assert!(m.html.contains("web &lt;b&gt; is down"), "name is escaped");
        assert!(!m.html.contains("secret"), "credentials are stripped");
        assert!(m.html.contains("Nothing listens on this port"));
        assert!(m.html.contains("https://status.example.com/dashboard/7"));
        assert!(m.html.contains("Status page: Shop"));
        assert!(m.html.contains("Last 3 checks, 50–100 ms"));
        assert!(m.html.contains("Down for") && m.text.contains("Down for: 1 h 5 min"));
    }

    #[test]
    fn recovery_and_subjects() {
        let c = ctx(Status::Up, true, "200 - OK");
        let m = render(&c, "status", "[ops]");
        assert!(!m.important);
        assert_eq!(m.subject, "[ops] [UP] web <b>");
        assert!(
            m.text.contains("Outage: 1 h 5 min")
                && m.text.contains("First error: connect ECONNREFUSED")
        );
        assert!(m.html.contains("Back up after 1 h 5 min of downtime."));
        // 65 minutes down: a write-up draft link to the status page editor (name escaped in HTML).
        assert!(
            m.text.contains("Write up this outage: https://status.example.com/status/shop/edit?writeupTitle=web+%3Cb%3E+outage&writeupContent=web+%3Cb%3E+was+down+from"),
            "{}",
            m.text
        );
        let d = ctx(Status::Down, true, "timeout\nmore");
        assert_eq!(
            subject(&d, kind(&d), "status", ""),
            "[DOWN] web <b> · timeout"
        );
        assert_eq!(subject(&d, kind(&d), "name", ""), "web <b>: DOWN");
        let mut x = ctx(Status::Down, true, "x");
        if let Some(m) = x.monitor.as_mut() {
            m.name = "a\r\nBcc: z@example.com".into();
        }
        assert!(!subject(&x, kind(&x), "status", "").contains(['\r', '\n']));
    }

    #[test]
    fn cert_and_test_mails() {
        let c = NotifyContext {
            msg: "cert".into(),
            details: json!({"kind": "cert", "days": 5, "monitorName": "shop", "monitorTarget": "https://shop.example.com",
                "chain": [{"cn": "shop.example.com", "type": "server", "days": 5}, {"cn": "R11", "type": "intermediate CA", "days": 400}]}),
            ..Default::default()
        };
        let m = render(&c, "", "");
        assert!(m.important && m.html.contains("A certificate of shop expires in 5 days"));
        assert!(m.text.contains("R11 (intermediate CA): 400 days"));
        let t = render(
            &NotifyContext {
                msg: "ruptime Testing".into(),
                ..Default::default()
            },
            "",
            "",
        );
        assert!(t.subject.starts_with("[Test] "));
        assert!(
            t.html.contains("This is a test message with sample data")
                && t.html.contains("Example API is down")
        );
    }
}
