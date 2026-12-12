//! Status page admin and incidents (upstream socket-handlers/status-page-socket-handler.js).
use crate::Path;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{get, post, put};
use axum::{Json, Router};
use base64::Engine;
use ruptime_core::{Incident, StatusPage, StatusPageGroup, StatusPageMonitor};
use ruptime_state::AppState;
use serde::Deserialize;
use serde_json::Value;
use sqlx::postgres::PgRow;
use sqlx::{PgConnection, PgPool, Row};

use crate::{Auth, Body, Result, bad, not_found};

pub(crate) fn routes<A: Auth>() -> Router<AppState> {
    Router::new()
        .route("/api/status-pages", get(list_h::<A>).post(create_h::<A>))
        .route(
            "/api/status-pages/{slug}",
            get(get_h::<A>).put(update_h::<A>).delete(delete_h::<A>),
        )
        .route(
            "/api/status-pages/{slug}/incidents",
            get(list_incidents_h::<A>).post(create_incident_h::<A>),
        )
        .route(
            "/api/incidents/{id}",
            put(update_incident_h::<A>).delete(delete_incident_h::<A>),
        )
        .route("/api/incidents/{id}/resolve", post(resolve_h::<A>))
        .route("/api/incidents/{id}/unpin", post(unpin_h::<A>))
        .route(
            "/api/status-pages/{slug}/incidents/unpin",
            post(unpin_all_h::<A>),
        )
}

const NOT_FOUND: &str = "Status Page is not found";
const PNG_HEADER: &str = "data:image/png;base64,";

/// Upstream checkSlug.
pub(crate) fn check_slug(slug: &str) -> Result<()> {
    let slug = slug.trim();
    if slug.is_empty() {
        return Err(bad("Slug cannot be empty"));
    }
    // /^[A-Za-z0-9]+(?:-[A-Za-z0-9]+)*$/
    let ok = slug
        .split('-')
        .all(|part| !part.is_empty() && part.chars().all(|c| c.is_ascii_alphanumeric()));
    if !ok {
        return Err(bad("Invalid Slug"));
    }
    Ok(())
}

const COLS: &str = "id, slug, title, description, icon, theme, accent_color, published, show_tags, show_powered_by, \
    show_certificate_expiry, footer_text, custom_css, analytics_id, analytics_type, analytics_script_url, rss_title, \
    show_only_last_heartbeat, show_language_switcher, auto_refresh_interval";

fn from_row(r: &PgRow) -> sqlx::Result<StatusPage> {
    Ok(StatusPage {
        id: r.try_get("id")?,
        slug: r.try_get("slug")?,
        title: r.try_get("title")?,
        description: r.try_get("description")?,
        icon: r.try_get("icon")?,
        theme: r.try_get("theme")?,
        accent_color: r.try_get("accent_color")?,
        published: r.try_get("published")?,
        show_tags: r.try_get("show_tags")?,
        show_powered_by: r.try_get("show_powered_by")?,
        show_certificate_expiry: r.try_get("show_certificate_expiry")?,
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

/// Full page with domains and groups.
async fn load(conn: &mut PgConnection, row: &PgRow) -> Result<StatusPage> {
    let mut sp = from_row(row)?;
    sp.domain_names = sqlx::query_scalar(
        "SELECT domain FROM status_page_domains WHERE status_page_id = $1 ORDER BY id",
    )
    .bind(sp.id)
    .fetch_all(&mut *conn)
    .await?;
    let groups: Vec<(i64, String, i32)> =
        sqlx::query_as("SELECT id, name, weight FROM status_page_groups WHERE status_page_id = $1 ORDER BY weight, id")
            .bind(sp.id)
            .fetch_all(&mut *conn)
            .await?;
    for (id, name, weight) in groups {
        let monitors: Vec<(i64, String, bool, Option<String>)> = sqlx::query_as(
            "SELECT gm.monitor_id, m.name, gm.send_url, gm.custom_url FROM status_page_group_monitors gm \
             JOIN monitors m ON m.id = gm.monitor_id WHERE gm.group_id = $1 ORDER BY gm.weight, gm.id",
        )
        .bind(id)
        .fetch_all(&mut *conn)
        .await?;
        let monitors = monitors
            .into_iter()
            .map(
                |(monitor_id, name, send_url, custom_url)| StatusPageMonitor {
                    monitor_id,
                    name,
                    send_url,
                    custom_url,
                    ..Default::default()
                },
            )
            .collect();
        sp.groups.push(StatusPageGroup {
            id,
            name,
            weight,
            monitors,
        });
    }
    Ok(sp)
}

pub(crate) async fn list(conn: &mut PgConnection) -> Result<Vec<StatusPage>> {
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM status_pages ORDER BY title, id"
    )))
    .fetch_all(&mut *conn)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in &rows {
        out.push(load(conn, r).await?);
    }
    Ok(out)
}

pub(crate) async fn get_by_slug(conn: &mut PgConnection, slug: &str) -> Result<StatusPage> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {COLS} FROM status_pages WHERE slug = $1"
    )))
    .bind(slug)
    .fetch_optional(&mut *conn)
    .await?
    .ok_or_else(|| not_found(NOT_FOUND))?;
    load(conn, &row).await
}

async fn slug_to_id(db: &PgPool, slug: &str) -> Result<i64> {
    sqlx::query_scalar("SELECT id FROM status_pages WHERE slug = $1")
        .bind(slug)
        .fetch_optional(db)
        .await?
        .ok_or_else(|| not_found("slug is not found"))
}

/// Upstream addStatusPage: returns the new page id.
pub(crate) async fn insert(conn: &mut PgConnection, title: &str, slug: &str) -> Result<i64> {
    let title = title.trim();
    let slug = slug.trim().to_lowercase();
    if title.is_empty() || slug.is_empty() {
        return Err(bad("Please input all fields"));
    }
    check_slug(&slug)?;
    let exists: bool =
        sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM status_pages WHERE slug = $1)")
            .bind(&slug)
            .fetch_one(&mut *conn)
            .await?;
    if exists {
        return Err(crate::Error::Conflict("Slug already exists".into()));
    }
    Ok(sqlx::query_scalar(
        "INSERT INTO status_pages (slug, title, theme, icon, auto_refresh_interval) VALUES ($1, $2, 'auto', '', 300) RETURNING id",
    )
    .bind(&slug)
    .bind(title)
    .fetch_one(&mut *conn)
    .await?)
}

/// Validate a logo: data URLs must be PNG (upstream "Only allowed PNG logo."). Stored inline as the data URL.
/// Theme is one of the known presets; the accent a "#rrggbb" colour (it lands in a style attribute).
/// Unknown themes (from imports or old backups) are stored as "auto" instead of failing the save.
fn theme(sp: &StatusPage) -> &str {
    match sp.theme.as_str() {
        t @ ("light" | "dark" | "contrast") => t,
        _ => "auto",
    }
}

fn check_look(sp: &StatusPage) -> Result<()> {
    if let Some(c) = &sp.accent_color
        && !(c.len() == 7 && c.starts_with('#') && c[1..].chars().all(|ch| ch.is_ascii_hexdigit()))
    {
        return Err(bad("Invalid accent colour"));
    }
    Ok(())
}

fn check_icon(icon: &Option<String>) -> Result<()> {
    let Some(icon) = icon.as_deref() else {
        return Ok(());
    };
    if !icon.starts_with("data:") {
        return Ok(());
    }
    let data = icon
        .strip_prefix(PNG_HEADER)
        .ok_or_else(|| bad("Only allowed PNG logo."))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|_| bad("Invalid PNG logo."))?;
    if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Err(bad("Only allowed PNG logo."));
    }
    Ok(())
}

const ANALYTICS_TYPES: [&str; 5] = ["google", "umami", "plausible", "matomo", "rybbit"];

/// Upstream saveStatusPage analytics checks; an empty type means none (NULL). The script URL ends up in a
/// `<script src>`, so only http(s) is accepted.
fn check_analytics(sp: &StatusPage) -> Result<Option<&str>> {
    let kind = sp
        .analytics_type
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty());
    if kind.is_some_and(|t| !ANALYTICS_TYPES.contains(&t)) {
        return Err(bad("Invalid analytics type"));
    }
    if let Some(url) = sp
        .analytics_script_url
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        let lower = url.to_ascii_lowercase();
        if !(lower.starts_with("http://") || lower.starts_with("https://")) {
            return Err(bad("Invalid analytics script URL"));
        }
    }
    Ok(kind)
}

/// Upstream saveStatusPage body: config, domains and groups for page `id`. Caller runs it in a transaction.
pub(crate) async fn save_content(conn: &mut PgConnection, id: i64, sp: &StatusPage) -> Result<()> {
    check_slug(&sp.slug)?;
    check_icon(&sp.icon)?;
    check_look(sp)?;
    let analytics_type = check_analytics(sp)?;
    sqlx::query(
        "UPDATE status_pages SET slug=$1, title=$2, description=$3, icon=$4, theme=$5, published=$6, show_tags=$7, \
         show_powered_by=$8, show_certificate_expiry=$9, footer_text=$10, custom_css=$11, analytics_id=$12, \
         auto_refresh_interval=$13, analytics_type=$14, analytics_script_url=$15, rss_title=$16, \
         show_only_last_heartbeat=$17, show_language_switcher=$18, accent_color=$20, modified_at=now() WHERE id=$19",
    )
    .bind(sp.slug.trim().to_lowercase())
    .bind(&sp.title)
    .bind(&sp.description)
    .bind(&sp.icon)
    .bind(theme(sp))
    .bind(sp.published)
    .bind(sp.show_tags)
    .bind(sp.show_powered_by)
    .bind(sp.show_certificate_expiry)
    .bind(&sp.footer_text)
    .bind(&sp.custom_css)
    .bind(&sp.analytics_id)
    .bind(sp.auto_refresh_interval)
    .bind(analytics_type)
    .bind(&sp.analytics_script_url)
    .bind(&sp.rss_title)
    .bind(sp.show_only_last_heartbeat)
    .bind(sp.show_language_switcher)
    .bind(id)
    .bind(&sp.accent_color)
    .execute(&mut *conn)
    .await?;

    // Domains: a domain used by another status page moves to this one (upstream updateDomainNameList).
    // Stored lowercase: host names are case-insensitive and the host lookup lowercases too.
    sqlx::query("DELETE FROM status_page_domains WHERE status_page_id = $1")
        .bind(id)
        .execute(&mut *conn)
        .await?;
    for domain in sp
        .domain_names
        .iter()
        .map(|d| d.trim().to_lowercase())
        .filter(|d| !d.is_empty())
    {
        sqlx::query("DELETE FROM status_page_domains WHERE domain = $1")
            .bind(&domain)
            .execute(&mut *conn)
            .await?;
        sqlx::query("INSERT INTO status_page_domains (status_page_id, domain) VALUES ($1, $2)")
            .bind(id)
            .bind(&domain)
            .execute(&mut *conn)
            .await?;
    }

    let mut kept = Vec::with_capacity(sp.groups.len());
    for (i, g) in sp.groups.iter().enumerate() {
        let weight = i as i32 + 1;
        let existing: Option<i64> = if g.id != 0 {
            sqlx::query_scalar("UPDATE status_page_groups SET name=$1, weight=$2 WHERE id=$3 AND status_page_id=$4 RETURNING id")
                .bind(&g.name)
                .bind(weight)
                .bind(g.id)
                .bind(id)
                .fetch_optional(&mut *conn)
                .await?
        } else {
            None
        };
        let gid = match existing {
            Some(gid) => gid,
            None => {
                sqlx::query_scalar(
                    "INSERT INTO status_page_groups (status_page_id, name, weight, public) VALUES ($1,$2,$3,TRUE) RETURNING id",
                )
                .bind(id)
                .bind(&g.name)
                .bind(weight)
                .fetch_one(&mut *conn)
                .await?
            }
        };
        sqlx::query("DELETE FROM status_page_group_monitors WHERE group_id = $1")
            .bind(gid)
            .execute(&mut *conn)
            .await?;
        for (j, m) in g.monitors.iter().enumerate() {
            sqlx::query(
                "INSERT INTO status_page_group_monitors (group_id, monitor_id, weight, send_url, custom_url) VALUES ($1,$2,$3,$4,$5)",
            )
            .bind(gid)
            .bind(m.monitor_id)
            .bind(j as i32 + 1)
            .bind(m.send_url)
            .bind(&m.custom_url)
            .execute(&mut *conn)
            .await?;
        }
        kept.push(gid);
    }
    sqlx::query("DELETE FROM status_page_groups WHERE status_page_id = $1 AND NOT (id = ANY($2))")
        .bind(id)
        .bind(&kept)
        .execute(&mut *conn)
        .await?;
    Ok(())
}

/// Point the entry page setting at `to` if it currently shows status page `from` (upstream entryPage handling).
async fn move_entry_page(conn: &mut PgConnection, from: &str, to: &str) -> Result<()> {
    sqlx::query("UPDATE settings SET value = $2 WHERE key = 'entryPage' AND value = $1")
        .bind(Value::String(format!("statusPage-{from}")))
        .bind(Value::String(to.to_string()))
        .execute(&mut *conn)
        .await?;
    Ok(())
}

pub(crate) async fn update(s: &AppState, slug: &str, sp: StatusPage) -> Result<StatusPage> {
    let mut tx = s.db.begin().await?;
    // FOR UPDATE: a concurrent rename of the same page waits, then finds the old slug gone (404),
    // so the entry page setting cannot be left pointing at a stale slug.
    let id = sqlx::query_scalar::<_, i64>("SELECT id FROM status_pages WHERE slug = $1 FOR UPDATE")
        .bind(slug)
        .fetch_optional(&mut *tx)
        .await?
        .ok_or_else(|| not_found(NOT_FOUND))?;
    save_content(&mut tx, id, &sp).await?;
    let new_slug = sp.slug.trim().to_lowercase();
    // The rename and the entry page follow-up commit together.
    if new_slug != slug {
        move_entry_page(&mut tx, slug, &format!("statusPage-{new_slug}")).await?;
    }
    let page = get_by_slug(&mut tx, &new_slug).await?;
    tx.commit().await?;
    Ok(page)
}

pub(crate) async fn remove(s: &AppState, slug: &str) -> Result<()> {
    let mut tx = s.db.begin().await?;
    // Domains, groups and incidents cascade.
    let res = sqlx::query("DELETE FROM status_pages WHERE slug = $1")
        .bind(slug)
        .execute(&mut *tx)
        .await?;
    if res.rows_affected() == 0 {
        return Err(not_found(NOT_FOUND));
    }
    move_entry_page(&mut tx, slug, "dashboard").await?;
    tx.commit().await?;
    Ok(())
}

async fn list_h<A: Auth>(_: A, State(s): State<AppState>) -> Result<Json<Vec<StatusPage>>> {
    Ok(Json(list(&mut *s.db.acquire().await?).await?))
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct NewPage {
    slug: String,
    title: String,
}

async fn create_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Body(p): Body<NewPage>,
) -> Result<Json<StatusPage>> {
    let mut conn = s.db.acquire().await?;
    insert(&mut conn, &p.title, &p.slug).await?;
    // Same connection: no second pool slot needed after the insert.
    Ok(Json(
        get_by_slug(&mut conn, &p.slug.trim().to_lowercase()).await?,
    ))
}

async fn get_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<StatusPage>> {
    Ok(Json(get_by_slug(&mut *s.db.acquire().await?, &slug).await?))
}

async fn update_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(slug): Path<String>,
    Body(sp): Body<StatusPage>,
) -> Result<Json<StatusPage>> {
    Ok(Json(update(&s, &slug, sp).await?))
}

async fn delete_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(slug): Path<String>,
) -> Result<StatusCode> {
    remove(&s, &slug).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------- incidents ----------

const STYLES: [&str; 6] = ["info", "warning", "danger", "primary", "light", "dark"];
const INCIDENT_COLS: &str =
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

/// Incident write body: like `Incident`, but a missing `pin` means pinned (upstream postIncident).
#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct IncidentInput {
    title: String,
    content: String,
    style: String,
    pin: Option<bool>,
}

impl From<IncidentInput> for Incident {
    fn from(i: IncidentInput) -> Self {
        Incident {
            title: i.title,
            content: i.content,
            style: i.style,
            pin: i.pin.unwrap_or(true),
            ..Default::default()
        }
    }
}

/// Upstream validateIncident; unknown styles fall back to "warning" as in editIncident.
fn validate_incident(i: &mut Incident) -> Result<()> {
    if i.title.trim().is_empty() {
        return Err(bad("Please input title"));
    }
    if i.content.trim().is_empty() {
        return Err(bad("Please input content"));
    }
    if !STYLES.contains(&i.style.as_str()) {
        i.style = "warning".into();
    }
    Ok(())
}

async fn get_incident(db: &PgPool, id: i64) -> Result<Incident> {
    let row = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {INCIDENT_COLS} FROM incidents WHERE id = $1"
    )))
    .bind(id)
    .fetch_optional(db)
    .await?
    .ok_or_else(|| not_found("Incident not found"))?;
    Ok(incident_from_row(&row)?)
}

pub(crate) async fn list_incidents(db: &PgPool, slug: &str) -> Result<Vec<Incident>> {
    let page = slug_to_id(db, slug).await?;
    let rows = sqlx::query(sqlx::AssertSqlSafe(format!(
        "SELECT {INCIDENT_COLS} FROM incidents WHERE status_page_id = $1 ORDER BY created_date DESC, id DESC"
    )))
    .bind(page)
    .fetch_all(db)
    .await?;
    Ok(rows
        .iter()
        .map(incident_from_row)
        .collect::<sqlx::Result<_>>()?)
}

pub(crate) async fn create_incident(db: &PgPool, slug: &str, mut i: Incident) -> Result<Incident> {
    let page = slug_to_id(db, slug).await?;
    validate_incident(&mut i)?;
    let id: i64 = sqlx::query_scalar(
        "INSERT INTO incidents (status_page_id, title, content, style, pin) VALUES ($1,$2,$3,$4,$5) RETURNING id",
    )
    .bind(page)
    .bind(&i.title)
    .bind(&i.content)
    .bind(&i.style)
    .bind(i.pin)
    .fetch_one(db)
    .await?;
    get_incident(db, id).await
}

pub(crate) async fn update_incident(db: &PgPool, id: i64, mut i: Incident) -> Result<Incident> {
    validate_incident(&mut i)?;
    let res = sqlx::query("UPDATE incidents SET title=$1, content=$2, style=$3, pin=$4, last_updated_date=now() WHERE id=$5")
        .bind(&i.title)
        .bind(&i.content)
        .bind(&i.style)
        .bind(i.pin)
        .bind(id)
        .execute(db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(not_found("Incident not found"));
    }
    get_incident(db, id).await
}

pub(crate) async fn resolve_incident(db: &PgPool, id: i64) -> Result<StatusCode> {
    exec_incident(db, "UPDATE incidents SET resolved = TRUE, pin = FALSE, last_updated_date = now() WHERE id = $1", id).await
}

async fn exec_incident(db: &PgPool, sql: &'static str, id: i64) -> Result<StatusCode> {
    if sqlx::query(sql).bind(id).execute(db).await?.rows_affected() == 0 {
        return Err(not_found("Incident not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}

async fn list_incidents_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(slug): Path<String>,
) -> Result<Json<Vec<Incident>>> {
    Ok(Json(list_incidents(&s.db, &slug).await?))
}

async fn create_incident_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(slug): Path<String>,
    Body(i): Body<IncidentInput>,
) -> Result<Json<Incident>> {
    Ok(Json(create_incident(&s.db, &slug, i.into()).await?))
}

async fn update_incident_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Body(i): Body<IncidentInput>,
) -> Result<Json<Incident>> {
    Ok(Json(update_incident(&s.db, id, i.into()).await?))
}

async fn delete_incident_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    exec_incident(&s.db, "DELETE FROM incidents WHERE id = $1", id).await
}

async fn resolve_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    resolve_incident(&s.db, id).await
}

async fn unpin_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    exec_incident(&s.db, "UPDATE incidents SET pin = FALSE WHERE id = $1", id).await
}

/// Upstream unpinIncident: unpins every pinned incident of the page.
async fn unpin_all_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(slug): Path<String>,
) -> Result<StatusCode> {
    let page = slug_to_id(&s.db, &slug).await?;
    sqlx::query("UPDATE incidents SET pin = FALSE WHERE status_page_id = $1 AND pin")
        .bind(page)
        .execute(&s.db)
        .await?;
    Ok(StatusCode::NO_CONTENT)
}
