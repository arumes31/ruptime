//! TLS info storage and certificate expiry notifications (upstream `updateTlsInfo`,
//! `checkCertExpiryNotifications`, `sendCertNotificationByTargetDays`).
use ruptime_core::{Monitor, Notification};
use ruptime_plugin::{NotifyContext, TlsInfo};
use ruptime_state::AppState;
use sqlx::{PgPool, Row};

pub(crate) async fn load(db: &PgPool, monitor_id: i64) -> anyhow::Result<Option<TlsInfo>> {
    let row = sqlx::query("SELECT valid, valid_to, days_remaining, subject, issuer, fingerprint256, chain FROM monitor_tls_info WHERE monitor_id = $1")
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
            fingerprint256: r.try_get("fingerprint256")?,
            chain: serde_json::from_value(r.try_get("chain")?).unwrap_or_default(),
        })
    })
    .transpose()
}

/// Upstream compares fingerprint256; subject + expiry stand in when a type reports none.
fn cert_changed(old: &TlsInfo, new: &TlsInfo) -> bool {
    match (&old.fingerprint256, &new.fingerprint256) {
        (Some(a), Some(b)) => a != b,
        _ => old.subject != new.subject || old.valid_to != new.valid_to,
    }
}

/// Store the info; a changed certificate clears the sent history.
async fn store(db: &PgPool, monitor_id: i64, tls: &TlsInfo) -> anyhow::Result<()> {
    if let Some(old) = load(db, monitor_id).await?
        && cert_changed(&old, tls)
    {
        sqlx::query(
            "DELETE FROM notification_sent_history WHERE type = 'certificate' AND monitor_id = $1",
        )
        .bind(monitor_id)
        .execute(db)
        .await?;
    }
    sqlx::query(
        "INSERT INTO monitor_tls_info (monitor_id, valid, valid_to, days_remaining, subject, issuer, fingerprint256, chain, updated_at)
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, now())
         ON CONFLICT (monitor_id) DO UPDATE SET valid = EXCLUDED.valid, valid_to = EXCLUDED.valid_to,
           days_remaining = EXCLUDED.days_remaining, subject = EXCLUDED.subject, issuer = EXCLUDED.issuer,
           fingerprint256 = EXCLUDED.fingerprint256, chain = EXCLUDED.chain, updated_at = now()",
    )
    .bind(monitor_id)
    .bind(tls.valid)
    .bind(tls.valid_to)
    .bind(tls.days_remaining)
    .bind(&tls.subject)
    .bind(&tls.issuer)
    .bind(&tls.fingerprint256)
    .bind(serde_json::to_value(&tls.chain)?)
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

/// Send `msg` to every notification; true when at least one succeeded. `details`: facts for rich
/// messages (see `NotifyContext::details`).
pub(crate) async fn send_all(
    state: &AppState,
    notifications: &[Notification],
    msg: &str,
    details: serde_json::Value,
) -> bool {
    let base_url = crate::beat::setting_string(&state.db, "primaryBaseURL").await;
    let timezone = crate::server_timezone(&state.db).await;
    let mut any_sent = false;
    for n in notifications {
        let ctx = NotifyContext {
            msg: msg.to_string(),
            monitor: None,
            heartbeat: None,
            http: state.http.clone(),
            base_url: base_url.clone(),
            timezone: timezone.clone(),
            last_down_time: None,
            details: details.clone(),
        };
        match crate::notify::send(state, n, ctx).await {
            Ok(_) => any_sent = true,
            Err(e) => tracing::error!("Cannot send expiry notification to {}: {e}", n.name),
        }
    }
    any_sent
}

/// The certificates upstream `checkCertExpiryNotifications` looks at, leaf first: (type, common
/// name, days remaining). Upstream walks the issuers and stops at a root of Node's trust store;
/// here the walk stops at the first "root CA" of the chain. Without a chain: the leaf alone.
fn expiring_certs(tls: &TlsInfo) -> Vec<(String, String, i64)> {
    if tls.chain.is_empty() {
        let cn = common_name(tls.subject.as_deref().unwrap_or_default()).to_string();
        return tls
            .days_remaining
            .map(|days| ("server".to_string(), cn, days))
            .into_iter()
            .collect();
    }
    tls.chain
        .iter()
        .take_while(|c| c.cert_type != "root CA")
        .filter_map(|c| {
            let cn = common_name(c.subject.as_deref().unwrap_or_default()).to_string();
            Some((c.cert_type.clone(), cn, c.days_remaining?))
        })
        .collect()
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
    // Upstream: nothing to do while the leaf's daysRemaining is missing or 0.
    if tls.days_remaining.is_none_or(|d| d == 0) {
        return Ok(());
    }
    let notifications = crate::beat::notification_list(&state.db, monitor.id).await?;
    if notifications.is_empty() {
        return Ok(());
    }
    let certs = expiring_certs(tls);
    for target in notify_days(&state.db, "tlsExpiryNotifyDays").await? {
        for (cert_type, cn, days_remaining) in &certs {
            // The sent history is per monitor and threshold, as upstream: the first certificate
            // of the chain to reach a threshold is the one reported for it.
            if *days_remaining > target
                || sent_within(&state.db, "certificate", monitor.id, target).await?
            {
                continue;
            }
            let url = monitor
                .url
                .as_deref()
                .map(ruptime_plugin::notify_util::redact_url);
            let msg = format!(
                "[{}][{}] {cert_type} certificate {cn} will expire in {days_remaining} days",
                monitor.name,
                url.as_deref().unwrap_or("undefined")
            );
            let details = serde_json::json!({
                "kind": "cert",
                "days": days_remaining,
                "monitorId": monitor.id,
                "monitorName": monitor.name,
                "monitorTarget": url,
                "chain": certs.iter().map(|(t, cn, d)| serde_json::json!({"type": t, "cn": cn, "days": d})).collect::<Vec<_>>(),
            });
            if send_all(state, &notifications, &msg, details).await {
                mark_sent(&state.db, "certificate", monitor.id, target).await?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ruptime_core::CertInfo;

    #[test]
    fn extracts_cn() {
        assert_eq!(common_name("CN=example.com, O=Org"), "example.com");
        assert_eq!(common_name("O=Org/CN=a.b"), "a.b");
        assert_eq!(common_name("example.com"), "example.com");
    }

    fn cert(kind: &str, cn: &str, days: Option<i64>) -> CertInfo {
        CertInfo {
            cert_type: kind.into(),
            subject: Some(format!("CN={cn}, O=Org")),
            days_remaining: days,
            ..Default::default()
        }
    }

    #[test]
    fn chain_is_walked_up_to_the_root() {
        let mut tls = TlsInfo {
            subject: Some("CN=leaf.example".into()),
            days_remaining: Some(5),
            ..Default::default()
        };
        assert_eq!(
            expiring_certs(&tls),
            vec![("server".to_string(), "leaf.example".to_string(), 5)]
        );
        tls.chain = vec![
            cert("server", "leaf.example", Some(5)),
            cert("intermediate CA", "R3", Some(3)),
            cert("intermediate CA", "no dates", None),
            cert("root CA", "Root X1", Some(1)),
        ];
        assert_eq!(
            expiring_certs(&tls),
            vec![
                ("server".to_string(), "leaf.example".to_string(), 5),
                ("intermediate CA".to_string(), "R3".to_string(), 3),
            ]
        );
        tls.chain = vec![cert("self-signed", "me", Some(2))];
        assert_eq!(expiring_certs(&tls).len(), 1);
    }

    #[test]
    fn change_is_detected_by_fingerprint_then_subject_and_expiry() {
        let fp = |f: Option<&str>, subject: &str| TlsInfo {
            fingerprint256: f.map(str::to_string),
            subject: Some(subject.into()),
            ..Default::default()
        };
        assert!(cert_changed(&fp(Some("AA"), "a"), &fp(Some("BB"), "a")));
        assert!(!cert_changed(&fp(Some("AA"), "a"), &fp(Some("AA"), "b")));
        assert!(cert_changed(&fp(None, "a"), &fp(Some("AA"), "b")));
        assert!(!cert_changed(&fp(None, "a"), &fp(Some("AA"), "a")));
    }
}
