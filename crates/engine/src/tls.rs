//! TLS info storage and certificate expiry notifications (upstream `updateTlsInfo`,
//! `checkCertExpiryNotifications`, `sendCertNotificationByTargetDays`).
use ruptime_core::{Monitor, Notification};
use ruptime_plugin::{NotifyContext, TlsInfo};
use ruptime_state::AppState;
use sqlx::{PgPool, Row};

pub(crate) async fn load(db: &PgPool, monitor_id: i64) -> anyhow::Result<Option<TlsInfo>> {
    let row = sqlx::query("SELECT valid, valid_to, days_remaining, subject, issuer FROM monitor_tls_info WHERE monitor_id = $1")
        .bind(monitor_id)
        .fetch_optional(db)
        .await?;
    row.map(|r| {
        Ok(TlsInfo {
            valid: r.try_get("valid")?,
            valid_to: r.try_get("valid_to")?,
            days_remaining: r.try_get("days_remaining")?,
            subject: r.try_get("subject")?,
            issuer: r.try_get("issuer")?,
        })
    })
    .transpose()
}

/// Store the info; a changed certificate clears the sent history. `TlsInfo` has no fingerprint,
/// so subject + expiry stand in for upstream's fingerprint256 comparison.
async fn store(db: &PgPool, monitor_id: i64, tls: &TlsInfo) -> anyhow::Result<()> {
    if let Some(old) = load(db, monitor_id).await?
        && (old.subject != tls.subject || old.valid_to != tls.valid_to)
    {
        sqlx::query(
            "DELETE FROM notification_sent_history WHERE type = 'certificate' AND monitor_id = $1",
        )
        .bind(monitor_id)
        .execute(db)
        .await?;
    }
    sqlx::query(
        "INSERT INTO monitor_tls_info (monitor_id, valid, valid_to, days_remaining, subject, issuer, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, now())
         ON CONFLICT (monitor_id) DO UPDATE SET valid = EXCLUDED.valid, valid_to = EXCLUDED.valid_to,
           days_remaining = EXCLUDED.days_remaining, subject = EXCLUDED.subject, issuer = EXCLUDED.issuer, updated_at = now()",
    )
    .bind(monitor_id)
    .bind(tls.valid)
    .bind(tls.valid_to)
    .bind(tls.days_remaining)
    .bind(&tls.subject)
    .bind(&tls.issuer)
    .execute(db)
    .await?;
    Ok(())
}

/// Common Name from a subject such as "CN=example.com, O=Org", else the subject itself.
fn common_name(subject: &str) -> &str {
    subject
        .split([',', '/'])
        .find_map(|part| part.trim().strip_prefix("CN="))
        .unwrap_or(subject)
}

/// Day thresholds from setting `key` (`tlsExpiryNotifyDays`, `domainExpiryNotifyDays`), reset to
/// the upstream default [7, 14, 21] when missing or invalid.
pub(crate) async fn notify_days(db: &PgPool, key: &str) -> anyhow::Result<Vec<i64>> {
    let value = ruptime_state::get_setting(db, key).await?;
    let parsed = value.as_ref().and_then(|v| match v {
        serde_json::Value::String(s) => serde_json::from_str::<Vec<i64>>(s).ok(),
        other => serde_json::from_value::<Vec<i64>>(other.clone()).ok(),
    });
    match parsed {
        Some(days) => Ok(days),
        None => {
            ruptime_state::set_setting(db, key, &serde_json::json!([7, 14, 21])).await?;
            Ok(vec![7, 14, 21])
        }
    }
}

/// Whether an expiry notification of `kind` was already sent at `target` days or closer.
pub(crate) async fn sent_within(
    db: &PgPool,
    kind: &str,
    monitor_id: i64,
    target: i64,
) -> anyhow::Result<bool> {
    let sent: Option<i64> = sqlx::query_scalar(
        "SELECT id FROM notification_sent_history WHERE type = $1 AND monitor_id = $2 AND days <= $3 LIMIT 1",
    )
    .bind(kind)
    .bind(monitor_id)
    .bind(target)
    .fetch_optional(db)
    .await?;
    Ok(sent.is_some())
}

pub(crate) async fn mark_sent(
    db: &PgPool,
    kind: &str,
    monitor_id: i64,
    target: i64,
) -> anyhow::Result<()> {
    sqlx::query("INSERT INTO notification_sent_history (type, monitor_id, days) VALUES ($1, $2, $3) ON CONFLICT DO NOTHING")
        .bind(kind)
        .bind(monitor_id)
        .bind(i32::try_from(target)?)
        .execute(db)
        .await?;
    Ok(())
}

/// Send `msg` to every notification; true when at least one succeeded.
pub(crate) async fn send_all(state: &AppState, notifications: &[Notification], msg: &str) -> bool {
    let mut any_sent = false;
    for n in notifications {
        let ctx = NotifyContext {
            msg: msg.to_string(),
            monitor: None,
            heartbeat: None,
            http: state.http.clone(),
            base_url: None,
            timezone: crate::beat::notify_timezone(&state.db).await,
            last_down_time: None,
        };
        match crate::notify::send(state, n, ctx).await {
            Ok(_) => any_sent = true,
            Err(e) => tracing::error!("Cannot send expiry notification to {}: {e}", n.name),
        }
    }
    any_sent
}

/// Upstream `handleTlsInfo`.
pub(crate) async fn handle(
    state: &AppState,
    monitor: &Monitor,
    tls: &TlsInfo,
) -> anyhow::Result<()> {
    store(&state.db, monitor.id, tls).await?;
    if monitor.ignore_tls || !monitor.expiry_notification {
        return Ok(());
    }
    let Some(days_remaining) = tls.days_remaining.filter(|d| *d != 0) else {
        return Ok(());
    };
    let notifications = crate::beat::notification_list(&state.db, monitor.id).await?;
    if notifications.is_empty() {
        return Ok(());
    }
    let cn = common_name(tls.subject.as_deref().unwrap_or_default()).to_string();
    for target in notify_days(&state.db, "tlsExpiryNotifyDays").await? {
        if days_remaining > target
            || sent_within(&state.db, "certificate", monitor.id, target).await?
        {
            continue;
        }
        let msg = format!(
            "[{}][{}] server certificate {cn} will expire in {days_remaining} days",
            monitor.name,
            monitor.url.as_deref().unwrap_or("undefined")
        );
        if send_all(state, &notifications, &msg).await {
            mark_sent(&state.db, "certificate", monitor.id, target).await?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::common_name;

    #[test]
    fn extracts_cn() {
        assert_eq!(common_name("CN=example.com, O=Org"), "example.com");
        assert_eq!(common_name("O=Org/CN=a.b"), "a.b");
        assert_eq!(common_name("example.com"), "example.com");
    }
}
