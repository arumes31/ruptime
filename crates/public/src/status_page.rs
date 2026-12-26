//! Public status page routes (upstream status-page-router.js, model/status_page.js, api-router.js entry page).
//! Unpublished pages answer like missing ones: 404 on the JSON, heartbeat, manifest and RSS routes, and an N/A
//! badge (upstream's answer for a missing page). Upstream serves unpublished pages anyway.
use std::collections::{BTreeMap, HashMap};

use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, header};
use axum::response::{IntoResponse, Response};
use chrono::{DateTime, Utc};
use ruptime_core::{
    Heartbeat, Incident, Maintenance, MonitorTag, PublicStatusPage, Status, StatusPage,
    StatusPageGroup, StatusPageHeartbeats, StatusPageMonitor,
};
use ruptime_state::AppState;
use serde_json::{Value, json};
use sqlx::postgres::PgRow;
use sqlx::{AssertSqlSafe, PgPool, Row};

use crate::badges::{DEFAULT_STYLE, DOWN_COLOR, UP_COLOR, Values, svg_response};
use crate::{Fail, Params, param, recent_heartbeats, setting_is_true, tls_infos};

const NOT_FOUND: &str = "Status Page Not Found";

/// The published page with this slug (upstream lowercases slugs).
pub(crate) async fn find_page(db: &PgPool, slug: &str) -> sqlx::Result<Option<PgRow>> {
    sqlx::query("SELECT * FROM status_pages WHERE slug = $1 AND published")
        .bind(slug.to_lowercase())
        .fetch_optional(db)
        .await
}

/// Monitor ids in the public groups of a page (upstream `monitor_group` x `group` query).
async fn public_monitor_ids(db: &PgPool, page_id: i64) -> sqlx::Result<Vec<i64>> {
    sqlx::query_scalar(
        "SELECT gm.monitor_id FROM status_page_group_monitors gm JOIN status_page_groups g ON g.id = gm.group_id
         WHERE g.public AND g.status_page_id = $1 ORDER BY g.weight, g.id, gm.weight, gm.id",
    )
    .bind(page_id)
    .fetch_all(db)
    .await
}

/// Request host as upstream reads it: `X-Forwarded-Host` when `trustProxy` is on, else `Host` (port kept / stripped).
pub(crate) async fn request_host(
    db: &PgPool,
    headers: &HeaderMap,
    keep_port: bool,
) -> sqlx::Result<String> {
    let header_str = |h: &str| {
        headers
            .get(h)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    if setting_is_true(db, "trustProxy").await?
        && let Some(h) = header_str("x-forwarded-host")
    {
        return Ok(h);
    }
    let host = header_str("host").unwrap_or_default();
    if keep_port {
        return Ok(host);
    }
    // Express `request.hostname`: drop the port, keep IPv6 brackets.
    let end = if host.starts_with('[') {
        host.find(']').map_or(host.len(), |i| i + 1)
    } else {
        host.find(':').unwrap_or(host.len())
    };
    Ok(host[..end].to_string())
}

pub(crate) async fn slug_for_request(
    db: &PgPool,
    headers: &HeaderMap,
) -> sqlx::Result<Option<String>> {
    let host = request_host(db, headers, false).await?;
    sqlx::query_scalar(
        "SELECT p.slug FROM status_page_domains d JOIN status_pages p ON p.id = d.status_page_id WHERE d.domain = $1",
    )
    .bind(host.to_lowercase())
    .fetch_optional(db)
    .await
}

/// GET /api/entry (port/API.md shape).
pub async fn entry(State(state): State<AppState>, headers: HeaderMap) -> Result<Json<Value>, Fail> {
    let slug = slug_for_request(&state.db, &headers).await?;
    Ok(Json(json!({ "status_page_slug": slug })))
}

/// GET /api/entry-page (upstream shape).
pub async fn entry_page(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Value>, Fail> {
    if let Some(slug) = slug_for_request(&state.db, &headers).await? {
        return Ok(Json(
            json!({ "type": "statusPageMatchedDomain", "statusPageSlug": slug }),
        ));
    }
    let entry_page = ruptime_state::get_setting(&state.db, "entryPage")
        .await?
        .unwrap_or_else(|| json!("dashboard"));
    Ok(Json(
        json!({ "type": "entryPage", "entryPage": entry_page }),
    ))
}

pub(crate) fn page_config(r: &PgRow) -> sqlx::Result<StatusPage> {
    Ok(StatusPage {
        // The numeric id is not public (upstream `toPublicJSON` leaves it out).
        id: 0,
        slug: r.try_get("slug")?,
        title: r.try_get("title")?,
        description: r.try_get("description")?,
        // upstream `getIcon()`
        icon: Some(
            r.try_get::<Option<String>, _>("icon")?
                .unwrap_or_else(|| "/icon.svg".into()),
        ),
        theme: r.try_get("theme")?,
        accent_color: r.try_get("accent_color")?,
        published: r.try_get("published")?,
        show_tags: r.try_get("show_tags")?,
        show_powered_by: r.try_get("show_powered_by")?,
        show_certificate_expiry: r.try_get("show_certificate_expiry")?,
        // Domain names are not public (upstream `toPublicJSON` leaves them out).
        domain_names: vec![],
        footer_text: r.try_get("footer_text")?,
        custom_css: r.try_get("custom_css")?,
        analytics_id: r.try_get("analytics_id")?,
        analytics_type: r.try_get("analytics_type")?,
        analytics_script_url: r.try_get("analytics_script_url")?,
        rss_title: r.try_get("rss_title")?,
        show_only_last_heartbeat: r.try_get("show_only_last_heartbeat")?,
        show_language_switcher: r.try_get("show_language_switcher")?,
        auto_refresh_interval: r.try_get("auto_refresh_interval")?,
        groups: vec![],
    })
}

/// Tags of each monitor in `ids`, in tag-assignment order, in one query.
async fn monitor_tags(db: &PgPool, ids: &[i64]) -> sqlx::Result<HashMap<i64, Vec<MonitorTag>>> {
    let rows = sqlx::query(
        "SELECT mt.id, mt.monitor_id, mt.tag_id, t.name, t.color, mt.value
         FROM monitor_tags mt JOIN tags t ON t.id = mt.tag_id WHERE mt.monitor_id = ANY($1) ORDER BY mt.id",
    )
    .bind(ids)
    .fetch_all(db)
    .await?;
    let mut map: HashMap<i64, Vec<MonitorTag>> = HashMap::new();
    for r in &rows {
        let tag = MonitorTag {
            id: r.try_get("id")?,
            monitor_id: r.try_get("monitor_id")?,
            tag_id: r.try_get("tag_id")?,
            name: r.try_get("name")?,
            color: r.try_get("color")?,
            value: r.try_get("value")?,
        };
        map.entry(tag.monitor_id).or_default().push(tag);
    }
    Ok(map)
}

/// Public groups with their monitors (upstream `Group.toPublicJSON` / `Monitor.toPublicJSON`).
async fn public_groups(
    db: &PgPool,
    page_id: i64,
    page: &StatusPage,
) -> sqlx::Result<Vec<StatusPageGroup>> {
    let groups = sqlx::query(
        "SELECT id, name, weight FROM status_page_groups WHERE public AND status_page_id = $1 ORDER BY weight, id",
    )
    .bind(page_id)
    .fetch_all(db)
    .await?;
    let rows = sqlx::query(
        "SELECT gm.group_id, m.id, m.name, m.url, m.type, gm.send_url, gm.custom_url
         FROM status_page_group_monitors gm JOIN status_page_groups g ON g.id = gm.group_id
         JOIN monitors m ON m.id = gm.monitor_id
         WHERE g.public AND g.status_page_id = $1 ORDER BY gm.weight, gm.id",
    )
    .bind(page_id)
    .fetch_all(db)
    .await?;
    let ids: Vec<i64> = rows
        .iter()
        .map(|r| r.try_get("id"))
        .collect::<sqlx::Result<_>>()?;
    let tags = if page.show_tags {
        monitor_tags(db, &ids).await?
    } else {
        HashMap::new()
    };
    let tls = if page.show_certificate_expiry {
        tls_infos(db, &ids).await?
    } else {
        HashMap::new()
    };
    let mut out = Vec::with_capacity(groups.len());
    for g in &groups {
        let group_id: i64 = g.try_get("id")?;
        let mut monitors = vec![];
        for r in &rows {
            if r.try_get::<i64, _>("group_id")? != group_id {
                continue;
            }
            let monitor_id: i64 = r.try_get("id")?;
            let send_url: bool = r.try_get("send_url")?;
            let url = if send_url {
                let own: Option<String> = r.try_get("url")?;
                r.try_get::<Option<String>, _>("custom_url")?
                    .or(own.map(|u| ruptime_plugin::notify_util::strip_login(&u)))
            } else {
                None
            };
            let tags = tags.get(&monitor_id).cloned().unwrap_or_default();
            // upstream `getCertExpiry`: days only for a valid certificate with days left, else validCert false.
            let cert_expiry_days = tls
                .get(&monitor_id)
                .filter(|t| t.valid)
                .and_then(|t| t.days_remaining)
                .filter(|d| *d != 0);
            monitors.push(StatusPageMonitor {
                monitor_id,
                name: r.try_get("name")?,
                send_url,
                // `url` already is the custom URL when one is set; the raw value stays private.
                custom_url: None,
                url,
                kind: Some(r.try_get("type")?),
                tags,
                cert_expiry_days,
                cert_valid: page
                    .show_certificate_expiry
                    .then_some(cert_expiry_days.is_some()),
            });
        }
        out.push(StatusPageGroup {
            id: group_id,
            name: g.try_get("name")?,
            weight: g.try_get("weight")?,
            monitors,
        });
    }
    Ok(out)
}

const INCIDENT_COLUMNS: &str =
    "id, status_page_id, title, content, style, pin, resolved, created_date, last_updated_date";

fn incident_from_row(r: &PgRow) -> sqlx::Result<Incident> {
    Ok(Incident {
        id: r.try_get("id")?,
        status_page_id: r.try_get("status_page_id")?,
        title: r.try_get("title")?,
        content: r.try_get("content")?,
        style: r.try_get("style")?,
        pin: r.try_get("pin")?,
        resolved: r.try_get("resolved")?,
        created_date: r.try_get("created_date")?,
        last_updated_date: r.try_get("last_updated_date")?,
    })
}

/// Pinned, unresolved incidents, newest first.
async fn incidents(db: &PgPool, page_id: i64) -> sqlx::Result<Vec<Incident>> {
    sqlx::query(AssertSqlSafe(format!(
        "SELECT {INCIDENT_COLUMNS} FROM incidents WHERE status_page_id = $1 AND pin AND NOT resolved ORDER BY created_date DESC"
    )))
    .bind(page_id)
    .fetch_all(db)
    .await?
    .iter()
    .map(incident_from_row)
    .collect()
}

/// upstream `INCIDENT_PAGE_SIZE` (src/util.ts).
const INCIDENT_PAGE_SIZE: i64 = 10;

/// A cursor as our JSON writes `createdDate` (RFC 3339) or as upstream's database does (`YYYY-MM-DD HH:mm:ss`, UTC).
/// `<created_date>|<id>` (keyset, so incidents sharing a timestamp are not skipped at a page boundary), or a
/// plain date as upstream sends (RFC 3339 or SQLite `YYYY-MM-DD HH:mm:ss[.f]`).
fn parse_cursor(s: &str) -> Option<(DateTime<Utc>, Option<i64>)> {
    match s.rsplit_once('|') {
        Some((date, id)) => Some((parse_date(date)?, Some(id.parse().ok()?))),
        None => Some((parse_date(s)?, None)),
    }
}

fn parse_date(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.with_timezone(&Utc))
        .or_else(|_| {
            chrono::NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S%.f").map(|t| t.and_utc())
        })
        .ok()
}

/// GET /api/status-page/{slug}/incident-history?cursor= (upstream `getIncidentHistory`): every incident of
/// the page, newest first, `INCIDENT_PAGE_SIZE` per page; `cursor` is the `created_date` of the last one seen.
pub async fn incident_history(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Params,
) -> Result<Json<Value>, Fail> {
    let db = &state.db;
    let row = find_page(db, &slug)
        .await?
        .ok_or_else(|| Fail(NOT_FOUND.into()))?;
    let page_id: i64 = row.try_get("id")?;
    let (cursor, cursor_id) = match param(&q, "cursor").filter(|c| !c.is_empty()) {
        Some(c) => {
            let (date, id) = parse_cursor(c).ok_or_else(|| Fail("Invalid cursor".into()))?;
            (Some(date), id)
        }
        None => (None, None),
    };
    let list: Vec<Incident> = sqlx::query(AssertSqlSafe(format!(
        "SELECT {INCIDENT_COLUMNS} FROM incidents WHERE status_page_id = $1 AND ($2::timestamptz IS NULL
           OR created_date < $2 OR ($4::bigint IS NOT NULL AND created_date = $2 AND id < $4))
         ORDER BY created_date DESC, id DESC LIMIT $3"
    )))
    .bind(page_id)
    .bind(cursor)
    .bind(INCIDENT_PAGE_SIZE)
    .bind(cursor_id)
    .fetch_all(db)
    .await?
    .iter()
    .map(incident_from_row)
    .collect::<sqlx::Result<_>>()?;
    let total: i64 = sqlx::query_scalar("SELECT count(*) FROM incidents WHERE status_page_id = $1")
        .bind(page_id)
        .fetch_one(db)
        .await?;
    let mut next_cursor = None;
    if let Some((last, last_id)) = list.last().and_then(|i| Some((i.created_date?, i.id))) {
        let more: bool = sqlx::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM incidents WHERE status_page_id = $1
               AND (created_date < $2 OR (created_date = $2 AND id < $3)))",
        )
        .bind(page_id)
        .bind(last)
        .bind(last_id)
        .fetch_one(db)
        .await?;
        next_cursor = more.then(|| {
            format!(
                "{}|{last_id}",
                last.to_rfc3339_opts(chrono::SecondsFormat::Micros, true)
            )
        });
    }
    Ok(Json(json!({
        "ok": true,
        "incidents": list,
        "total": total,
        "nextCursor": next_cursor,
        "hasMore": next_cursor.is_some(),
    })))
}

/// Maintenance windows of the page that are under maintenance right now (upstream `getMaintenanceList`).
async fn active_maintenance(db: &PgPool, page_id: i64) -> anyhow::Result<Vec<Maintenance>> {
    let rows = sqlx::query(
        "SELECT m.* FROM maintenance m JOIN maintenance_status_pages ms ON ms.maintenance_id = m.id
         WHERE ms.status_page_id = $1 ORDER BY m.id",
    )
    .bind(page_id)
    .fetch_all(db)
    .await?;
    let now = Utc::now();
    let server_tz = ruptime_engine::server_timezone(db).await;
    let mut out = vec![];
    for r in &rows {
        let mut m = Maintenance {
            id: r.try_get("id")?,
            title: r.try_get("title")?,
            description: r.try_get("description")?,
            strategy: r.try_get("strategy")?,
            active: r.try_get("active")?,
            start_date: r.try_get("start_date")?,
            end_date: r.try_get("end_date")?,
            start_time: r.try_get("start_time")?,
            end_time: r.try_get("end_time")?,
            weekdays: serde_json::from_value(r.try_get("weekdays")?)?,
            days_of_month: serde_json::from_value(r.try_get("days_of_month")?)?,
            interval_day: r.try_get("interval_day")?,
            cron: r.try_get("cron")?,
            duration: r.try_get("duration")?,
            timezone: r.try_get("timezone")?,
            created_at: r.try_get("created_at")?,
            // Monitor and status page ids stay private.
            ..Default::default()
        };
        ruptime_engine::maintenance::describe(&mut m, now, &server_tz);
        if m.status == "under-maintenance" {
            out.push(m);
        }
    }
    Ok(out)
}

pub(crate) async fn page_data(db: &PgPool, row: &PgRow) -> anyhow::Result<PublicStatusPage> {
    let id: i64 = row.try_get("id")?;
    let mut config = page_config(row)?;
    config.groups = public_groups(db, id, &config).await?;
    Ok(PublicStatusPage {
        incidents: incidents(db, id).await?,
        maintenance: active_maintenance(db, id).await?,
        config,
    })
}

/// GET /api/status-page/{slug}
pub async fn page(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<PublicStatusPage>, Fail> {
    let row = find_page(&state.db, &slug)
        .await?
        .ok_or_else(|| Fail(NOT_FOUND.into()))?;
    Ok(Json(page_data(&state.db, &row).await?))
}

/// GET /api/status-page/heartbeat/{slug}: last 100 beats (oldest first) and 24h uptime per public monitor.
/// An unknown slug answers empty lists, as upstream. `show_only_last_heartbeat` only changes what the UI draws.
pub async fn heartbeats(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<StatusPageHeartbeats>, Fail> {
    let mut out = StatusPageHeartbeats::default();
    let Some(row) = find_page(&state.db, &slug).await? else {
        return Ok(Json(out));
    };
    let ids = public_monitor_ids(&state.db, row.try_get("id")?).await?;
    let beats = recent_heartbeats(&state.db, &ids, 100).await?;
    for s in ruptime_engine::uptime::summary_many(&state.db, &ids).await? {
        let id = s.uptime.monitor_id;
        // Upstream toPublicJSON: only status, time and ping reach anonymous viewers; msg can hold response excerpts.
        let list = beats
            .get(&id)
            .into_iter()
            .flatten()
            .map(|h| Heartbeat {
                monitor_id: h.monitor_id,
                status: h.status,
                time: h.time,
                ping: h.ping,
                ..Default::default()
            })
            .collect();
        out.heartbeat_list.insert(id.to_string(), list);
        // upstream `get24Hour`
        out.uptime_list
            .insert(format!("{id}_24"), s.uptime.uptime_24h);
    }
    Ok(Json(out))
}

/// Latest status of every public monitor that has a beat.
async fn latest_statuses(db: &PgPool, page_id: i64) -> sqlx::Result<Vec<(i64, Heartbeat)>> {
    let ids = public_monitor_ids(db, page_id).await?;
    let latest = recent_heartbeats(db, &ids, 1).await?;
    Ok(ids
        .into_iter()
        .filter_map(|id| Some((id, latest.get(&id)?.last()?.clone())))
        .collect())
}

/// GET /api/status-page/{slug}/badge: overall status badge.
pub async fn badge(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    Query(q): Params,
) -> Result<Response, Fail> {
    let p = |k| param(&q, k);
    let style = p("style").unwrap_or(DEFAULT_STYLE);
    let beats = match find_page(&state.db, &slug).await? {
        Some(row) => latest_statuses(&state.db, row.try_get("id")?).await?,
        None => vec![],
    };
    let has = |s: Status| beats.iter().any(|(_, b)| b.status == s);
    let (has_up, has_down, has_maintenance) =
        (has(Status::Up), has(Status::Down), has(Status::Maintenance));
    let mut v = Values::na(style);
    if has_up || has_down || has_maintenance {
        let (color, message) = if has_maintenance {
            (p("maintenanceColor").unwrap_or("#808080"), "Maintenance")
        } else if has_up && !has_down {
            (p("upColor").unwrap_or(UP_COLOR), "Up")
        } else if has_up {
            (p("partialColor").unwrap_or("#F6BE00"), "Degraded")
        } else {
            (p("downColor").unwrap_or(DOWN_COLOR), "Down")
        };
        v.label = p("label").unwrap_or("").into();
        v.color = Some(color.into());
        v.message = message.into();
    }
    svg_response(&v)
}

/// GET /api/status-page/{slug}/manifest.json
pub async fn manifest(
    State(state): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<Value>, Fail> {
    let row = find_page(&state.db, &slug)
        .await?
        .ok_or_else(|| Fail("Not Found".into()))?;
    let slug: String = row.try_get("slug")?;
    let icon: Option<String> = row.try_get("icon")?;
    Ok(Json(json!({
        "name": row.try_get::<String, _>("title")?,
        "start_url": format!("/status/{slug}"),
        "display": "standalone",
        "icons": [{ "src": icon, "sizes": "128x128", "type": "image/png" }],
    })))
}

/// upstream `overallStatus` + `getStatusDescription`.
fn status_description(statuses: &[Status]) -> &'static str {
    if statuses.is_empty() {
        return "No Services";
    }
    if statuses.contains(&Status::Maintenance) {
        return "Under maintenance";
    }
    let has_up = statuses.contains(&Status::Up);
    if !has_up {
        "Degraded Service"
    } else if statuses.iter().all(|s| *s == Status::Up) {
        "All Systems Operational"
    } else {
        "Partially Degraded Service"
    }
}

/// Text escaping of the `xml` package `feed` uses: only `&`, `<` and `>`.
fn escape_text(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn cdata(s: &str) -> String {
    format!("<![CDATA[{}]]>", s.replace("]]>", "]]]]><![CDATA[>"))
}

fn rfc822(t: DateTime<Utc>) -> String {
    t.format("%a, %d %b %Y %H:%M:%S GMT").to_string()
}

struct FeedItem {
    title: String,
    description: String,
    guid: String,
    date: DateTime<Utc>,
}

/// RSS 2.0 in the layout of the `feed` npm package (`Feed#rss2()`), which upstream uses.
fn render_rss(title: &str, description: &str, link: &str, items: &[FeedItem]) -> String {
    let link = escape_text(link);
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<rss version=\"2.0\">\n    <channel>\n        <title>{}</title>\n        <link>{link}</link>\n        <description>{}</description>\n        <lastBuildDate>{}</lastBuildDate>\n        <docs>https://validator.w3.org/feed/docs/rss2.html</docs>\n        <generator>https://github.com/jpmonette/feed</generator>\n        <language>en</language>\n",
        escape_text(title),
        escape_text(description),
        rfc822(Utc::now()),
    );
    for i in items {
        out += &format!(
            "        <item>\n            <title>{}</title>\n            <link>{link}</link>\n            <guid>{}</guid>\n            <pubDate>{}</pubDate>\n{}        </item>\n",
            cdata(&i.title),
            escape_text(&i.guid),
            rfc822(i.date),
            // `feed` leaves out an empty description.
            if i.description.is_empty() {
                String::new()
            } else {
                format!(
                    "            <description>{}</description>\n",
                    cdata(&i.description)
                )
            },
        );
    }
    out + "    </channel>\n</rss>"
}

/// Timestamps as upstream's DB strings, e.g. "2026-01-01 12:00:00.000".
fn db_time(t: DateTime<Utc>) -> String {
    t.format("%Y-%m-%d %H:%M:%S%.3f").to_string()
}

/// Scheme of the server's own listener: HTTPS when both TLS env vars are set (port/API.md, ruptime-server).
fn listener_scheme() -> &'static str {
    let set = |k| std::env::var_os(k).is_some_and(|v| !v.is_empty());
    if set("RUPTIME_SSL_KEY") && set("RUPTIME_SSL_CERT") {
        "https"
    } else {
        "http"
    }
}

/// GET /status/{slug}/rss
pub async fn rss(
    State(state): State<AppState>,
    Path(slug): Path<String>,
    headers: HeaderMap,
) -> Result<Response, Fail> {
    let slug = slug.to_lowercase();
    let Some(row) = find_page(&state.db, &slug).await? else {
        // upstream's RSS route falls through to the SPA for an unknown slug
        return Ok(crate::html::not_found_index(&state).await);
    };
    let data = page_data(&state.db, &row).await?;
    let host = request_host(&state.db, &headers, true).await?;
    let trust_proxy = setting_is_true(&state.db, "trustProxy").await?;
    let forwarded_proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(',').next())
        .map(str::trim)
        .filter(|_| trust_proxy);
    let proto = forwarded_proto.unwrap_or(listener_scheme());
    let feed_url = format!("{proto}://{host}/status/{slug}");

    let mut items: Vec<FeedItem> = data
        .incidents
        .iter()
        .map(|i| {
            let updated = i
                .last_updated_date
                .or(i.created_date)
                .unwrap_or_else(Utc::now);
            FeedItem {
                title: i.title.clone(),
                description: i.content.clone(),
                guid: format!("i{}-{}", i.id, db_time(updated)),
                date: updated,
            }
        })
        .collect();
    let mut statuses = vec![];
    let names: BTreeMap<i64, &str> = data
        .config
        .groups
        .iter()
        .flat_map(|g| &g.monitors)
        .map(|m| (m.monitor_id, m.name.as_str()))
        .collect();
    for (id, beat) in latest_statuses(&state.db, row.try_get("id")?).await? {
        statuses.push(beat.status);
        if beat.status == Status::Down {
            let name = names.get(&id).copied().unwrap_or_default();
            let time = db_time(beat.time);
            items.push(FeedItem {
                title: format!("{name} is down"),
                description: format!("{name} has been down since {time} UTC"),
                // upstream reads an undefined `monitorID` here ("undefined-<time>"); the monitor id keeps guids unique.
                guid: format!("{id}-{time}"),
                date: beat.time,
            });
        }
    }
    let title = match data.config.rss_title.as_deref().filter(|t| !t.is_empty()) {
        Some(t) => t.to_string(),
        None if data.config.title.is_empty() => "ruptime RSS Feed".to_string(),
        None => format!("{} RSS Feed", data.config.title),
    };
    let description = format!("Current status: {}", status_description(&statuses));
    let body = render_rss(&title, &description, &feed_url, &items);
    Ok((
        [(header::CONTENT_TYPE, "application/rss+xml; charset=utf-8")],
        body,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn descriptions() {
        assert_eq!(status_description(&[]), "No Services");
        assert_eq!(
            status_description(&[Status::Up, Status::Up]),
            "All Systems Operational"
        );
        assert_eq!(
            status_description(&[Status::Up, Status::Down]),
            "Partially Degraded Service"
        );
        assert_eq!(
            status_description(&[Status::Up, Status::Pending]),
            "Partially Degraded Service"
        );
        assert_eq!(status_description(&[Status::Down]), "Degraded Service");
        assert_eq!(
            status_description(&[Status::Up, Status::Maintenance]),
            "Under maintenance"
        );
    }

    #[test]
    fn rss_layout_matches_feed_package() {
        let date = DateTime::parse_from_rfc3339("2026-01-01T00:00:00Z")
            .map(|d| d.with_timezone(&Utc))
            .expect("date");
        let items = [FeedItem {
            title: "Inc <1>".into(),
            description: "a ]]> b".into(),
            guid: "i1-x".into(),
            date,
        }];
        let rss = render_rss(
            "My Page RSS Feed",
            "Current status: Degraded Service",
            "http://h/status/x",
            &items,
        );
        assert!(rss.starts_with("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<rss version=\"2.0\">\n    <channel>\n        <title>My Page RSS Feed</title>\n        <link>http://h/status/x</link>\n"));
        assert!(rss.contains("        <item>\n            <title><![CDATA[Inc <1>]]></title>\n            <link>http://h/status/x</link>\n            <guid>i1-x</guid>\n            <pubDate>Thu, 01 Jan 2026 00:00:00 GMT</pubDate>\n            <description><![CDATA[a ]]]]><![CDATA[> b]]></description>\n        </item>\n"));
        assert!(rss.ends_with("    </channel>\n</rss>"));
    }
}
