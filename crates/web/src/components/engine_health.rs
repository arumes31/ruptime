//! Compact engine health in the header: checks per minute, with database write time, stuck loops and
//! the notification retry queue in the tooltip.
use std::time::Duration;

use leptos::prelude::*;
use serde::Deserialize;

use crate::api;
use crate::i18n::{t, tf};

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
pub struct Health {
    pub checks_per_minute: u64,
    pub store_ms: Option<f64>,
    pub stalled: bool,
    pub notification_queue: i64,
}

/// "ok", "warn" (notifications waiting for a retry) or "bad" (a monitor loop is stuck).
pub fn level(h: &Health) -> &'static str {
    if h.stalled {
        "bad"
    } else if h.notification_queue > 0 {
        "warn"
    } else {
        "ok"
    }
}

#[component]
pub fn EngineHealth() -> impl IntoView {
    let health = RwSignal::new(None::<Health>);
    let refresh = move || {
        leptos::task::spawn_local(async move {
            if let Ok(h) = api::get::<Health>("/api/engine/health").await {
                health.set(Some(h));
            }
        })
    };
    refresh();
    if let Ok(h) = set_interval_with_handle(refresh, Duration::from_secs(30)) {
        on_cleanup(move || h.clear());
    }
    move || {
        health.get().map(|h| {
            let tip = [
                tf("engineChecksPerMinute", &[&h.checks_per_minute.to_string()]),
                tf(
                    "engineWriteTime",
                    &[&h.store_ms.map_or("–".into(), |ms| format!("{ms:.1}"))],
                ),
                if h.stalled {
                    t("engineStalled")
                } else {
                    t("engineRunning")
                },
                tf("engineQueue", &[&h.notification_queue.to_string()]),
            ]
            .join("\n");
            view! {
                <span class=format!("engine-pill {}", level(&h)) title=tip>
                    <span class="dot"></span>
                    {format!("{}/min", h.checks_per_minute)}
                </span>
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn health_levels() {
        let ok = Health::default();
        assert_eq!(level(&ok), "ok");
        assert_eq!(
            level(&Health {
                notification_queue: 2,
                ..ok.clone()
            }),
            "warn"
        );
        assert_eq!(
            level(&Health {
                stalled: true,
                ..ok
            }),
            "bad"
        );
    }
}
