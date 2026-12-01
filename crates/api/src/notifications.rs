//! Tags and notifications (upstream server.js addTag/editTag/deleteTag, notification.js save/delete/send).
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::{post, put};
use axum::{Json, Router};
use kuma_core::{JsonMap, LiveEvent, Notification, Tag};
use kuma_plugin::NotifyContext;
use kuma_state::AppState;
use sqlx::types::Json as SqlJson;
use sqlx::{PgConnection, PgPool};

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
        .route(
            "/api/notifications",
            axum::routing::get(list_h::<A>).post(create_h::<A>),
        )
        .route("/api/notifications/test", post(test_h::<A>))
        .route(
            "/api/notifications/{id}",
            put(update_h::<A>).delete(delete_h::<A>),
        )
}

// ---------- tags ----------

pub(crate) async fn list_tags(db: &PgPool) -> Result<Vec<Tag>> {
    let rows: Vec<(i64, String, String)> =
        sqlx::query_as("SELECT id, name, color FROM tags ORDER BY id")
            .fetch_all(db)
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
    Ok(Json(list_tags(&s.db).await?))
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

// ---------- notifications ----------

pub(crate) async fn list(db: &PgPool) -> Result<Vec<Notification>> {
    let rows: Vec<(i64, String, String, SqlJson<JsonMap>, bool, bool)> = sqlx::query_as(
        "SELECT id, name, provider, config, active, is_default FROM notifications ORDER BY id",
    )
    .fetch_all(db)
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
    Ok(Json(list(&s.db).await?))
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
    let base_url = kuma_state::get_setting(&s.db, "primaryBaseURL")
        .await?
        .and_then(|v| v.as_str().map(str::to_string))
        .filter(|v| !v.is_empty());
    let ctx = NotifyContext {
        msg: format!("{} Testing", n.name),
        monitor: None,
        heartbeat: None,
        http: s.http.clone(),
        base_url,
    };
    match kuma_engine::notify::send(s, n, ctx).await {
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
