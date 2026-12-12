//! Row of coloured beat blocks, newest on the right (upstream HeartbeatBar.vue).
use chrono::{DateTime, Utc};
use leptos::prelude::*;
use ruptime_core::{Heartbeat, Status};

use super::format::fmt_datetime;
use crate::i18n::{t, tf};
use crate::state;

/// Slots drawn; blocks that don't fit the width are clipped on the left by CSS.
const SLOTS: usize = 100;
/// Compact list bars show at most ~30 blocks (the start snapshot has 40); fewer slots keep rows cheap
/// to build while scrolling.
const SMALL_SLOTS: usize = 40;

fn beat_class(s: Status) -> &'static str {
    match s {
        Status::Up => "beat up",
        Status::Down => "beat down",
        Status::Pending => "beat pending",
        Status::Maintenance => "beat maintenance",
    }
}

/// Upstream timeSinceFirstBeat: "Nm" or "Nh".
pub fn since_first(first: DateTime<Utc>, now: DateTime<Utc>) -> String {
    let minutes = (now - first).num_minutes();
    if minutes > 60 {
        format!("{}h", minutes / 60)
    } else {
        format!("{minutes}m")
    }
}

/// Upstream timeSinceLastBeat: "now" within two intervals, else "Nm ago" / "Nh ago". `None` = now.
pub fn since_last(last: DateTime<Utc>, now: DateTime<Utc>, interval: i32) -> Option<String> {
    let secs = (now - last).num_seconds();
    if secs < i64::from(interval.max(1)) * 2 {
        None
    } else if secs < 3600 {
        Some(format!("{}m", (secs as f64 / 60.0).round()))
    } else {
        Some(format!("{}h", (secs as f64 / 3600.0).round()))
    }
}

/// `beats`: oldest first. `small`: compact height for lists. `interval`: monitor interval in seconds
/// (for the "now" tolerance of the elapsed-time row, shown on full-size bars per the `styleElapsedTime` setting).
#[component]
pub fn HeartbeatBar(
    #[prop(into)] beats: Signal<Vec<Heartbeat>>,
    #[prop(optional)] small: bool,
    #[prop(optional)] interval: Option<i32>,
) -> impl IntoView {
    // Appearance setting saved by the settings page: "no-line" (default), "with-line" or "none".
    let elapsed_style = state::local_get("styleElapsedTime").unwrap_or_else(|| "no-line".into());
    let elapsed = move || {
        if small || elapsed_style == "none" {
            return None;
        }
        let (first, last) = beats.with(|b| {
            let shown = &b[b.len().saturating_sub(SLOTS)..];
            (shown.len() > 4).then(|| (shown.first().map(|b| b.time), shown.last().map(|b| b.time)))
        })?;
        let now = Utc::now();
        let first = since_first(first?, now);
        let last = match since_last(last?, now, interval.unwrap_or(60)) {
            Some(ago) => tf("time ago", &[&ago]),
            None => t("now"),
        };
        let line = elapsed_style == "with-line";
        Some(view! {
            <div class="hp-elapsed word">
                <span>{first}</span>
                {line.then(|| view! { <span class="connecting-line"></span> })}
                <span>{last}</span>
            </div>
        })
    };
    let slots = if small { SMALL_SLOTS } else { SLOTS };
    view! {
        <div class="hp-bar" class:hp-small=small>
            {move || {
                beats.with(|b| {
                    let pad = slots.saturating_sub(b.len());
                    let empty = (0..pad).map(|_| view! { <div class="beat empty"></div> }.into_any());
                    let full = b.iter().rev().take(slots).rev().map(|hb| {
                        let title = if hb.msg.is_empty() {
                            fmt_datetime(&hb.time)
                        } else {
                            format!("{}\n{}", fmt_datetime(&hb.time), hb.msg)
                        };
                        view! { <div class=beat_class(hb.status) title=title></div> }.into_any()
                    });
                    empty.chain(full).collect::<Vec<_>>()
                })
            }}
        </div>
        {elapsed}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    #[test]
    fn elapsed_labels() {
        let now = Utc::now();
        assert_eq!(since_first(now - Duration::minutes(30), now), "30m");
        assert_eq!(since_first(now - Duration::minutes(150), now), "2h");
        assert_eq!(since_last(now - Duration::seconds(90), now, 60), None);
        assert_eq!(
            since_last(now - Duration::minutes(10), now, 60).as_deref(),
            Some("10m")
        );
        assert_eq!(
            since_last(now - Duration::hours(3), now, 60).as_deref(),
            Some("3h")
        );
    }
}
