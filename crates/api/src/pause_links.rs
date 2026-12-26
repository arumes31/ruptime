//! Single-use links from DOWN alert mails: `GET /pause/{token}` shows a confirm page (mail scanners
//! prefetch links, so GET changes nothing), `POST` pauses the monitor or silences it with a one-off
//! maintenance window. The token is the credential; only its SHA-256 is stored (see the engine).

use axum::extract::State;
use axum::http::header::{CACHE_CONTROL, HeaderName};
use axum::http::request::Parts;
use axum::response::Html;
use axum::routing::get;
use axum::{Form, Router};
use chrono::Utc;
use ruptime_core::Maintenance;
use ruptime_state::AppState;
use serde::Deserialize;
use sha2::Digest;

use crate::{Path, Result};

pub(crate) fn routes() -> Router<AppState> {
    Router::new().route("/pause/{token}", get(show_h).post(use_h))
}

fn hash(token: &str) -> String {
    sha2::Sha256::digest(token.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// Not to be stored by browsers or proxies: the address is the credential.
type Page = ([(HeaderName, &'static str); 1], Html<String>);

fn page(body: &str) -> Page {
    let html = Html(format!(
        r#"<!DOCTYPE html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex"><title>ruptime</title></head><body style="font-family:system-ui,sans-serif;max-width:32rem;margin:3rem auto;padding:0 1rem;line-height:1.5">{body}</body></html>"#
    ));
    ([(CACHE_CONTROL, "no-store")], html)
}

const GONE: &str = "<h1>Link no longer valid</h1><p>It was already used or has expired. Open ruptime to pause the monitor.</p>";

async fn show_h(State(s): State<AppState>, Path(token): Path<String>) -> Result<Page> {
    let name: Option<String> = sqlx::query_scalar(
        "SELECT m.name FROM pause_links l JOIN monitors m ON m.id = l.monitor_id
         WHERE l.token_hash = $1 AND l.used_at IS NULL AND l.expires_at > now()",
    )
    .bind(hash(&token))
    .fetch_optional(&s.db)
    .await?;
    let Some(name) = name else {
        return Ok(page(GONE));
    };
    let button = |hours: i32, label: &str| {
        format!(
            r#"<button name="hours" value="{hours}" style="margin:0 .5rem .5rem 0;padding:.5rem 1rem;font-size:1rem">{label}</button>"#
        )
    };
    Ok(page(&format!(
        "<h1>{}</h1><p>Silence its notifications for a while with a maintenance window, or pause its checks until someone resumes it. The link works once.</p><form method=\"post\">{}{}{}</form>",
        esc(&name),
        button(1, "Silence 1 hour"),
        button(4, "Silence 4 hours"),
        button(0, "Pause until resumed"),
    )))
}

#[derive(Deserialize)]
struct Choice {
    hours: i32,
}

async fn use_h(
    State(s): State<AppState>,
    Path(token): Path<String>,
    mut parts: Parts,
    Form(c): Form<Choice>,
) -> Result<Page> {
    if !matches!(c.hours, 0 | 1 | 4) {
        return Err(crate::bad("Invalid choice"));
    }
    // Consumed atomically: a second request finds nothing.
    let row: Option<(i64, String)> = sqlx::query_as(
        "UPDATE pause_links l SET used_at = now() FROM monitors m
         WHERE l.token_hash = $1 AND l.used_at IS NULL AND l.expires_at > now() AND m.id = l.monitor_id
         RETURNING m.id, m.name",
    )
    .bind(hash(&token))
    .fetch_optional(&s.db)
    .await?;
    let Some((id, name)) = row else {
        return Ok(page(GONE));
    };
    let done = apply(&s, id, &name, c.hours).await;
    let done = match done {
        Ok(d) => d,
        Err(e) => {
            // Not used after all: the link works again.
            sqlx::query("UPDATE pause_links SET used_at = NULL WHERE token_hash = $1")
                .bind(hash(&token))
                .execute(&s.db)
                .await?;
            return Err(e);
        }
    };
    tracing::info!("monitor {id}: {done} via an alert link");
    let action = if c.hours == 0 {
        "alert_link.pause"
    } else {
        "alert_link.silence"
    };
    let details = serde_json::json!({ "hours": c.hours });
    let ip = ruptime_auth::client_ip(&s, &mut parts).await;
    let target = id.to_string();
    // Nobody is signed in: whoever holds the alert mail can use the link.
    ruptime_auth::audit::record(
        &s.db,
        None,
        "Alert link",
        action,
        &target,
        details,
        Some(&ip),
    )
    .await;
    Ok(page(&format!(
        "<h1>Done</h1><p>{} is {done}.</p>",
        esc(&name)
    )))
}

async fn apply(s: &AppState, id: i64, name: &str, hours: i32) -> Result<String> {
    Ok(if hours == 0 {
        crate::monitors::set_active(s, id, false).await?;
        "paused until someone resumes it in ruptime".to_string()
    } else {
        let now = Utc::now();
        let m = Maintenance {
            title: format!("Silenced from an alert: {name}"),
            strategy: "single".into(),
            active: true,
            start_date: Some(now),
            end_date: Some(now + chrono::Duration::hours(i64::from(hours))),
            timezone: Some("UTC".into()),
            monitor_ids: vec![id],
            ..Default::default()
        };
        crate::maintenance::upsert(s, m, None).await?;
        format!(
            "silenced for {} hour{}",
            hours,
            if hours == 1 { "" } else { "s" }
        )
    })
}
