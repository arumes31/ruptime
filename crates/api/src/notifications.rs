//! Tags and notifications (upstream server.js addTag/editTag/deleteTag, notification.js save/delete/send).
use crate::Path;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::{post, put};
use axum::{Json, Router};
use ruptime_core::{JsonMap, LiveEvent, Notification, Tag};
use ruptime_plugin::NotifyContext;
use ruptime_state::AppState;
use sqlx::PgConnection;
use sqlx::types::Json as SqlJson;

use crate::{Auth, Body, Msg, Result, bad, emit, not_found};

pub(crate) fn routes<A: Auth>() -> Router<AppState> {
    Router::new()
        .route(
            "/api/tags",
            axum::routing::get(list_tags_h::<A>).post(create_tag_h::<A>),
        )
        .route(
            "/api/tags/{id}",
            put(update_tag_h::<A>).delete(delete_tag_h::<A>),
        )
        .route("/api/tags/{id}/monitors", put(tag_monitors_h::<A>))
        .route(
            "/api/notifications",
            axum::routing::get(list_h::<A>).post(create_h::<A>),
        )
        .route("/api/notifications/test", post(test_h::<A>))
        .route("/api/notifications/preview", post(preview_h::<A>))
        .route(
            "/api/notifications/{id}",
            put(update_h::<A>).delete(delete_h::<A>),
        )
}

// ---------- tags ----------

pub(crate) async fn list_tags(conn: &mut PgConnection) -> Result<Vec<Tag>> {
    let rows: Vec<(i64, String, String)> =
        sqlx::query_as("SELECT id, name, color FROM tags ORDER BY id")
            .fetch_all(conn)
            .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, color)| Tag { id, name, color })
        .collect())
}

pub(crate) async fn save_tag(conn: &mut PgConnection, t: &Tag, id: Option<i64>) -> Result<Tag> {
    if t.name.trim().is_empty() {
        return Err(bad("Tag name is required"));
    }
    let id: Option<i64> = match id {
        None => {
            sqlx::query_scalar("INSERT INTO tags (name, color) VALUES ($1, $2) RETURNING id")
                .bind(t.name.trim())
                .bind(&t.color)
                .fetch_optional(&mut *conn)
                .await?
        }
        Some(id) => {
            sqlx::query_scalar("UPDATE tags SET name = $1, color = $2 WHERE id = $3 RETURNING id")
                .bind(t.name.trim())
                .bind(&t.color)
                .bind(id)
                .fetch_optional(&mut *conn)
                .await?
        }
    };
    let id = id.ok_or_else(|| not_found("Tag not found"))?;
    Ok(Tag {
        id,
        name: t.name.trim().to_string(),
        color: t.color.clone(),
    })
}

async fn list_tags_h<A: Auth>(_: A, State(s): State<AppState>) -> Result<Json<Vec<Tag>>> {
    Ok(Json(list_tags(&mut *s.db.acquire().await?).await?))
}

async fn create_tag_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Body(t): Body<Tag>,
) -> Result<Json<Tag>> {
    let mut conn = s.db.acquire().await?;
    Ok(Json(save_tag(&mut conn, &t, None).await?))
}

async fn update_tag_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Body(t): Body<Tag>,
) -> Result<Json<Tag>> {
    let mut conn = s.db.acquire().await?;
    Ok(Json(save_tag(&mut conn, &t, Some(id)).await?))
}

async fn delete_tag_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    let res = sqlx::query("DELETE FROM tags WHERE id = $1")
        .bind(id)
        .execute(&s.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(not_found("Tag not found"));
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(serde::Deserialize, Default)]
#[serde(default)]
struct TagMonitors {
    monitor_ids: Vec<i64>,
    value: Option<String>,
    /// Only add the tag to these monitors; other holders keep it (bulk "Add tag").
    add: bool,
}

/// Upstream TagEditDialog: the tag ends up on exactly these monitors. Monitors that already carry it keep
/// their values; new ones get `value` (default empty). Returns the monitors whose tags changed.
pub(crate) async fn set_tag_monitors(
    conn: &mut PgConnection,
    tag_id: i64,
    monitor_ids: &[i64],
    value: &str,
    add: bool,
) -> Result<Vec<i64>> {
    let exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tags WHERE id = $1)")
        .bind(tag_id)
        .fetch_one(&mut *conn)
        .await?;
    if !exists {
        return Err(not_found("Tag not found"));
    }
    let mut changed: Vec<i64> = sqlx::query_scalar(
        "DELETE FROM monitor_tags WHERE tag_id = $1 AND NOT (monitor_id = ANY($2)) AND NOT $3 RETURNING monitor_id",
    )
    .bind(tag_id)
    .bind(monitor_ids)
    .bind(add)
    .fetch_all(&mut *conn)
    .await?;
    changed.extend(
        sqlx::query_scalar::<_, i64>(
            "INSERT INTO monitor_tags (monitor_id, tag_id, value) SELECT m.id, $1, $3 FROM monitors m \
             WHERE m.id = ANY($2) AND NOT EXISTS (SELECT 1 FROM monitor_tags mt WHERE mt.monitor_id = m.id \
             AND mt.tag_id = $1) RETURNING monitor_id",
        )
        .bind(tag_id)
        .bind(monitor_ids)
        .bind(value)
        .fetch_all(&mut *conn)
        .await?,
    );
    changed.sort_unstable();
    changed.dedup();
    Ok(changed)
}

async fn tag_monitors_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Body(b): Body<TagMonitors>,
) -> Result<StatusCode> {
    let mut tx = s.db.begin().await?;
    let changed = set_tag_monitors(
        &mut tx,
        id,
        &b.monitor_ids,
        b.value.as_deref().unwrap_or_default(),
        b.add,
    )
    .await?;
    tx.commit().await?;
    crate::monitors::emit_changed(&s, &changed).await?;
    Ok(StatusCode::NO_CONTENT)
}

// ---------- notifications ----------

pub(crate) async fn list(conn: &mut PgConnection) -> Result<Vec<Notification>> {
    let rows: Vec<(i64, String, String, SqlJson<JsonMap>, bool, bool)> = sqlx::query_as(
        "SELECT id, name, provider, config, active, is_default FROM notifications ORDER BY id",
    )
    .fetch_all(conn)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(id, name, provider, config, active, is_default)| Notification {
                id,
                name,
                provider,
                config: config.0,
                active,
                is_default,
                apply_existing: false,
            },
        )
        .collect())
}

pub(crate) fn check_provider(state: &AppState, n: &Notification) -> Result<()> {
    if state.notifiers.get(&n.provider).is_none() {
        return Err(bad(format!(
            "Unknown notification provider: {}",
            n.provider
        )));
    }
    Ok(())
}

/// Insert or update; `apply_existing` attaches it to every monitor (one-time, not stored).
pub(crate) async fn save(
    conn: &mut PgConnection,
    n: &Notification,
    id: Option<i64>,
) -> Result<Notification> {
    let id: Option<i64> = match id {
        None => sqlx::query_scalar(
            "INSERT INTO notifications (name, provider, config, active, is_default) VALUES ($1,$2,$3,$4,$5) RETURNING id",
        )
        .bind(&n.name)
        .bind(&n.provider)
        .bind(SqlJson(&n.config))
        .bind(n.active)
        .bind(n.is_default)
        .fetch_optional(&mut *conn)
        .await?,
        Some(id) => sqlx::query_scalar(
            "UPDATE notifications SET name=$1, provider=$2, config=$3, active=$4, is_default=$5 WHERE id=$6 RETURNING id",
        )
        .bind(&n.name)
        .bind(&n.provider)
        .bind(SqlJson(&n.config))
        .bind(n.active)
        .bind(n.is_default)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await?,
    };
    let id = id.ok_or_else(|| not_found("notification not found"))?;
    if n.apply_existing {
        sqlx::query(
            "INSERT INTO monitor_notifications (monitor_id, notification_id) SELECT id, $1 FROM monitors ON CONFLICT DO NOTHING",
        )
        .bind(id)
        .execute(&mut *conn)
        .await?;
    }
    Ok(Notification {
        id,
        apply_existing: false,
        ..n.clone()
    })
}

async fn save_h(s: &AppState, n: Notification, id: Option<i64>) -> Result<Json<Notification>> {
    check_provider(s, &n)?;
    let mut tx = s.db.begin().await?;
    let saved = save(&mut tx, &n, id).await?;
    tx.commit().await?;
    emit(s, LiveEvent::NotificationsChanged);
    Ok(Json(saved))
}

async fn list_h<A: Auth>(_: A, State(s): State<AppState>) -> Result<Json<Vec<Notification>>> {
    Ok(Json(list(&mut *s.db.acquire().await?).await?))
}

async fn create_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Body(n): Body<Notification>,
) -> Result<Json<Notification>> {
    save_h(&s, n, None).await
}

async fn update_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
    Body(n): Body<Notification>,
) -> Result<Json<Notification>> {
    save_h(&s, n, Some(id)).await
}

async fn delete_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Path(id): Path<i64>,
) -> Result<StatusCode> {
    let res = sqlx::query("DELETE FROM notifications WHERE id = $1")
        .bind(id)
        .execute(&s.db)
        .await?;
    if res.rows_affected() == 0 {
        return Err(not_found("notification not found"));
    }
    emit(&s, LiveEvent::NotificationsChanged);
    Ok(StatusCode::NO_CONTENT)
}

pub(crate) async fn test(s: &AppState, n: &Notification) -> Result<Msg> {
    check_provider(s, n)?;
    let ctx = NotifyContext {
        msg: format!("{} Testing", n.name),
        monitor: None,
        heartbeat: None,
        http: s.http.clone(),
        base_url: crate::system::setting_str(&s.db, "primaryBaseURL").await?,
        timezone: ruptime_engine::server_timezone(&s.db).await,
        last_down_time: None,
        details: Default::default(),
    };
    match ruptime_engine::notify::send(s, n, ctx).await {
        Ok(msg) => Ok(Msg { msg }),
        Err(e) => Err(bad(format!("{e:#}"))),
    }
}

async fn test_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Body(n): Body<Notification>,
) -> Result<Json<Msg>> {
    Ok(Json(test(&s, &n).await?))
}

/// Config keys holding a Liquid message template (the `…Template` fields, custom subject and bodies).
fn template_keys(config: &JsonMap) -> Vec<(String, String)> {
    config
        .iter()
        .filter(|(k, _)| {
            let l = k.to_ascii_lowercase();
            l.ends_with("template") || l.ends_with("custombody") || l == "customsubject"
        })
        .filter_map(|(k, v)| {
            v.as_str()
                .filter(|s| !s.trim().is_empty())
                .map(|s| (k.clone(), s.to_string()))
        })
        .collect()
}

#[derive(serde::Serialize)]
struct Rendered {
    key: String,
    output: String,
}

/// Renders the notification's templates for a sample DOWN beat of an example HTTP monitor.
async fn preview_h<A: Auth>(
    _: A,
    State(s): State<AppState>,
    Body(n): Body<Notification>,
) -> Result<Json<Vec<Rendered>>> {
    let monitor = ruptime_core::Monitor {
        id: 1,
        name: "Example monitor".into(),
        kind: "http".into(),
        url: Some("https://example.com/health".into()),
        ..Default::default()
    };
    let now = chrono::Utc::now();
    let beat = ruptime_core::Heartbeat {
        id: 1,
        monitor_id: 1,
        status: ruptime_core::Status::Down,
        msg: "Connection timed out".into(),
        time: now,
        ping: None,
        duration: 60,
        important: true,
        retries: 0,
        down_count: 0,
        response: None,
        notice: None,
    };
    let ctx = NotifyContext {
        msg: format!("[{}] [🔴 Down] {}", monitor.name, beat.msg),
        monitor: Some(monitor),
        heartbeat: Some(beat),
        http: s.http.clone(),
        base_url: crate::system::setting_str(&s.db, "primaryBaseURL").await?,
        timezone: ruptime_engine::server_timezone(&s.db).await,
        last_down_time: Some(now),
        details: Default::default(),
    };
    template_keys(&n.config)
        .into_iter()
        .map(|(key, t)| {
            ruptime_plugin::notify_util::render_template(&t, &ctx)
                .map(|output| Rendered { key, output })
                .map_err(|e| bad(format!("{e:#}")))
        })
        .collect::<Result<Vec<_>>>()
        .map(Json)
}
