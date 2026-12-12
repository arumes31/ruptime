//! JSON backup export / import. Import remaps every id reference to the ids created in this database.
use std::collections::HashMap;

use axum::extract::{DefaultBodyLimit, State};
use axum::http::StatusCode;
use axum::routing::post;
use axum::{Json, Router};
use chrono::{DateTime, Utc};
use ruptime_core::{
    DockerHost, LiveEvent, Maintenance, Monitor, MonitorTag, Notification, Proxy, RemoteBrowser,
    StatusPage, Tag,
};
use ruptime_state::{AppState, EngineCmd};
use serde::{Deserialize, Serialize};
use sqlx::PgConnection;

use crate::{
    Auth, Body, Result, bad, emit, engine, gen_secret, infra, maintenance, monitors, notifications,
    status_pages,
};

pub(crate) fn routes<A: Auth>() -> Router<AppState> {
    Router::new()
        .route("/api/backup/export", post(export_h::<A>))
        // Backups can be far larger than the 2 MB default body limit.
        .route(
            "/api/backup/import",
            post(import_h::<A>).layer(DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
}

/// Every collection is required (export always writes them all, possibly empty), so a truncated or
/// foreign document is rejected before overwrite deletes anything.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Backup {
    pub version: String,
    #[serde(default)]
    pub created_at: Option<DateTime<Utc>>,
    pub monitors: Vec<Monitor>,
    pub notifications: Vec<Notification>,
    pub tags: Vec<Tag>,
    pub proxies: Vec<Proxy>,
    pub docker_hosts: Vec<DockerHost>,
    pub remote_browsers: Vec<RemoteBrowser>,
    pub status_pages: Vec<StatusPage>,
    pub maintenance: Vec<Maintenance>,
}

/// All reads run in one REPEATABLE READ snapshot, so links never point at rows deleted mid-export.
pub(crate) async fn export(s: &AppState) -> Result<Backup> {
    let tz = ruptime_engine::server_timezone(&s.db).await;
    let mut tx = s.db.begin().await?;
    sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
        .execute(&mut *tx)
        .await?;
    let backup = Backup {
        version: env!("CARGO_PKG_VERSION").into(),
        created_at: Some(Utc::now()),
        monitors: monitors::list(&mut tx).await?,
        notifications: notifications::list(&mut tx).await?,
        tags: notifications::list_tags(&mut tx).await?,
        proxies: infra::list_proxies(&mut tx).await?,
        docker_hosts: infra::list_docker(&mut tx).await?,
        remote_browsers: infra::list_browsers(&mut tx).await?,
        status_pages: status_pages::list(&mut tx).await?,
        maintenance: maintenance::list(&mut tx, &tz).await?,
    };
    tx.commit().await?;
    Ok(backup)
}

/// Reject parent chains that loop (including a monitor that is its own parent) before writing anything.
fn check_hierarchy(monitors: &[Monitor]) -> Result<()> {
    let parents: HashMap<i64, i64> = monitors
        .iter()
        .filter_map(|m| m.parent_id.map(|p| (m.id, p)))
        .collect();
    for m in monitors {
        let mut seen = vec![m.id];
        let mut next = parents.get(&m.id);
        while let Some(&p) = next {
            if seen.contains(&p) {
                return Err(bad(format!("Invalid Monitor Group: {}", m.name)));
            }
            seen.push(p);
            next = parents.get(&p);
        }
    }
    Ok(())
}

/// Id of an existing row matching `key` (skip mode identity: name / slug / title).
/// `key -> id` of the rows present before the import (first id per key, like upstream's lookups
/// against pre-import data), so two same-named items of one backup are both imported.
async fn existing(conn: &mut PgConnection, sql: &'static str) -> Result<HashMap<String, i64>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(sql).fetch_all(&mut *conn).await?;
    let mut map = HashMap::new();
    for (key, id) in rows {
        map.entry(key).or_insert(id);
    }
    Ok(map)
}

fn remap(map: &HashMap<i64, i64>, id: Option<i64>) -> Option<i64> {
    id.and_then(|i| map.get(&i).copied())
}

/// mode "overwrite": delete monitors, notifications, tags, proxies, docker hosts, remote browsers, status pages and
/// maintenance, then import everything. mode "skip": keep existing items with the same name (status pages: slug,
/// maintenance: title, proxies: protocol+host+port) and import only the rest.
pub(crate) async fn import(s: &AppState, mut data: Backup, mode: &str) -> Result<()> {
    let overwrite = match mode {
        "skip" => false,
        "overwrite" => true,
        _ => return Err(bad("Invalid import mode, use skip or overwrite")),
    };
    // Export always sets `version`; without it the body is not a backup, and overwrite would wipe everything.
    if data.version.is_empty() {
        return Err(bad("Invalid backup file"));
    }
    for m in &mut data.monitors {
        monitors::validate(s, m)?;
    }
    check_hierarchy(&data.monitors)?;
    for n in &data.notifications {
        notifications::check_provider(s, n)?;
    }
    for p in &data.proxies {
        infra::validate_proxy(p)?;
    }
    for m in &mut data.maintenance {
        maintenance::validate(m)?;
    }

    let mut tx = s.db.begin().await?;
    let old_monitors: Vec<i64> = if overwrite {
        let ids = sqlx::query_scalar("SELECT id FROM monitors")
            .fetch_all(&mut *tx)
            .await?;
        for table in [
            "monitors",
            "notifications",
            "tags",
            "proxies",
            "docker_hosts",
            "remote_browsers",
            "status_pages",
            "maintenance",
        ] {
            sqlx::query(sqlx::AssertSqlSafe(format!("DELETE FROM {table}")))
                .execute(&mut *tx)
                .await?;
        }
        ids
    } else {
        vec![]
    };

    // Overwrite mode emptied the tables above, so these lookups find nothing there.
    let found = existing(&mut tx, "SELECT name, id FROM tags ORDER BY id").await?;
    let mut tag_map = HashMap::new();
    for t in &data.tags {
        let id = match found.get(&t.name) {
            Some(&id) => id,
            None => notifications::save_tag(&mut tx, t, None).await?.id,
        };
        tag_map.insert(t.id, id);
    }

    let found = existing(&mut tx, "SELECT name, id FROM notifications ORDER BY id").await?;
    let mut notif_map = HashMap::new();
    for n in &data.notifications {
        let id = match found.get(&n.name) {
            Some(&id) => id,
            None => {
                let n = Notification {
                    apply_existing: false,
                    ..n.clone()
                };
                notifications::save(&mut tx, &n, None).await?.id
            }
        };
        notif_map.insert(n.id, id);
    }

    let mut proxy_map = HashMap::new();
    for p in &data.proxies {
        let found: Option<i64> = if overwrite {
            None
        } else {
            sqlx::query_scalar(
                "SELECT id FROM proxies WHERE protocol = $1 AND host = $2 AND port = $3",
            )
            .bind(&p.protocol)
            .bind(&p.host)
            .bind(p.port)
            .fetch_optional(&mut *tx)
            .await?
        };
        let id = match found {
            Some(id) => id,
            None => {
                infra::save_proxy(
                    &mut tx,
                    &Proxy {
                        apply_existing: false,
                        ..p.clone()
                    },
                    None,
                )
                .await?
                .id
            }
        };
        proxy_map.insert(p.id, id);
    }

    let found = existing(&mut tx, "SELECT name, id FROM docker_hosts ORDER BY id").await?;
    let mut docker_map = HashMap::new();
    for d in &data.docker_hosts {
        let id = match found.get(&d.name) {
            Some(&id) => id,
            None => infra::save_docker(&mut tx, d, None).await?.id,
        };
        docker_map.insert(d.id, id);
    }

    let found = existing(&mut tx, "SELECT name, id FROM remote_browsers ORDER BY id").await?;
    let mut browser_map = HashMap::new();
    for b in &data.remote_browsers {
        let id = match found.get(&b.name) {
            Some(&id) => id,
            None => infra::save_browser(&mut tx, b, None).await?.id,
        };
        browser_map.insert(b.id, id);
    }

    let found = existing(&mut tx, "SELECT name, id FROM monitors ORDER BY id").await?;
    let mut monitor_map = HashMap::new();
    let mut created = Vec::new();
    for m in &data.monitors {
        if let Some(&id) = found.get(&m.name) {
            monitor_map.insert(m.id, id);
            continue;
        }
        let mut nm = m.clone();
        nm.parent_id = None;
        nm.notification_ids = m
            .notification_ids
            .iter()
            .filter_map(|i| notif_map.get(i).copied())
            .collect();
        nm.notification_delays = m
            .notification_delays
            .iter()
            .filter_map(|(i, d)| notif_map.get(i).map(|n| (*n, *d)))
            .collect();
        nm.tags = m
            .tags
            .iter()
            .filter_map(|t| {
                tag_map.get(&t.tag_id).map(|&tag_id| MonitorTag {
                    tag_id,
                    ..t.clone()
                })
            })
            .collect();
        nm.proxy_id = remap(&proxy_map, m.proxy_id);
        nm.docker_host_id = remap(&docker_map, m.docker_host_id);
        nm.remote_browser_id = remap(&browser_map, m.remote_browser_id);
        if let Some(token) = &nm.push_token {
            let taken: bool =
                sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM monitors WHERE push_token = $1)")
                    .bind(token)
                    .fetch_one(&mut *tx)
                    .await?;
            if taken {
                nm.push_token = Some(gen_secret(32));
            }
        }
        let id = monitors::save(&mut tx, &nm, None).await?;
        monitor_map.insert(m.id, id);
        created.push(id);
    }
    // Parents in a second pass, once every monitor has its new id.
    for m in &data.monitors {
        if let (Some(&id), Some(parent)) =
            (monitor_map.get(&m.id), remap(&monitor_map, m.parent_id))
            && created.contains(&id)
        {
            sqlx::query("UPDATE monitors SET parent_id = $1 WHERE id = $2")
                .bind(parent)
                .bind(id)
                .execute(&mut *tx)
                .await?;
        }
    }

    let found = existing(&mut tx, "SELECT slug, id FROM status_pages ORDER BY id").await?;
    let mut page_map = HashMap::new();
    for sp in &data.status_pages {
        let id = match found.get(&sp.slug) {
            Some(&id) => id,
            None => {
                let id = status_pages::insert(&mut tx, &sp.title, &sp.slug).await?;
                let mut sp = sp.clone();
                for g in &mut sp.groups {
                    g.id = 0;
                    g.monitors
                        .retain_mut(|gm| match monitor_map.get(&gm.monitor_id) {
                            Some(&mid) => {
                                gm.monitor_id = mid;
                                true
                            }
                            None => false,
                        });
                }
                status_pages::save_content(&mut tx, id, &sp).await?;
                id
            }
        };
        page_map.insert(sp.id, id);
    }

    let found = existing(&mut tx, "SELECT title, id FROM maintenance ORDER BY id").await?;
    for mt in &data.maintenance {
        if found.contains_key(&mt.title) {
            continue;
        }
        let mut mt = mt.clone();
        mt.monitor_ids = mt
            .monitor_ids
            .iter()
            .filter_map(|i| monitor_map.get(i).copied())
            .collect();
        mt.status_page_ids = mt
            .status_page_ids
            .iter()
            .filter_map(|i| page_map.get(i).copied())
            .collect();
        maintenance::save(&mut tx, &mt, None).await?;
    }
    // An entry page whose status page did not survive the import falls back to the dashboard.
    sqlx::query(
        "UPDATE settings SET value = '\"dashboard\"' WHERE key = 'entryPage' AND value #>> '{}' LIKE 'statusPage-%'          AND NOT EXISTS (SELECT 1 FROM status_pages WHERE 'statusPage-' || slug = settings.value #>> '{}')",
    )
    .execute(&mut *tx)
    .await?;
    // Read the new monitors before commit so nothing fallible sits between commit and the notifications.
    let new_monitors: Vec<Monitor> = monitors::list(&mut tx)
        .await?
        .into_iter()
        .filter(|m| created.contains(&m.id))
        .collect();
    tx.commit().await?;

    for id in old_monitors {
        engine(s, EngineCmd::Stop(id));
        emit(s, LiveEvent::MonitorDeleted { id });
    }
    for m in new_monitors {
        if m.active {
            engine(s, EngineCmd::Restart(m.id));
        }
        emit(s, LiveEvent::MonitorChanged(m));
    }
    emit(s, LiveEvent::NotificationsChanged);
    maintenance::changed(s);
    Ok(())
}

/// Backups hold every stored secret: export and import ask for the password again and are audited.
async fn reauth(
    s: &AppState,
    user: Option<&ruptime_auth::AuthUser>,
    headers: &axum::http::HeaderMap,
    password: &str,
    action: &str,
    details: serde_json::Value,
) -> Result<()> {
    let Some(u) = user else {
        return Ok(());
    };
    if let Err(msg) = ruptime_auth::reauthenticate(&s.db, u.id, password, headers).await? {
        return Err(bad(msg));
    }
    ruptime_auth::audit::record(&s.db, Some(u.id), &u.username, action, "", details, None).await;
    Ok(())
}

#[derive(Deserialize)]
struct ExportRequest {
    #[serde(default)]
    password: String,
}

async fn export_h<A: Auth>(
    a: A,
    State(s): State<AppState>,
    headers: axum::http::HeaderMap,
    Body(req): Body<ExportRequest>,
) -> Result<impl axum::response::IntoResponse> {
    reauth(
        &s,
        a.user(),
        &headers,
        &req.password,
        "backup.export",
        serde_json::json!({}),
    )
    .await?;
    Ok((
        [
            (axum::http::header::CACHE_CONTROL, "no-store"),
            (
                axum::http::header::CONTENT_DISPOSITION,
                "attachment; filename=\"ruptime-backup.json\"",
            ),
        ],
        Json(export(&s).await?),
    ))
}

#[derive(Deserialize)]
struct ImportRequest {
    data: Backup,
    mode: String,
    #[serde(default)]
    password: String,
}

async fn import_h<A: Auth>(
    a: A,
    State(s): State<AppState>,
    headers: axum::http::HeaderMap,
    Body(req): Body<ImportRequest>,
) -> Result<StatusCode> {
    reauth(
        &s,
        a.user(),
        &headers,
        &req.password,
        "backup.import",
        serde_json::json!({ "mode": req.mode }),
    )
    .await?;
    import(&s, req.data, &req.mode).await?;
    Ok(StatusCode::NO_CONTENT)
}
