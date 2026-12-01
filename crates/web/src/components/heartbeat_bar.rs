//! Row of coloured beat blocks, newest on the right (upstream HeartbeatBar.vue).
use kuma_core::{Heartbeat, Status};
use leptos::prelude::*;

use super::format::fmt_datetime;

/// Slots drawn; blocks that don't fit the width are clipped on the left by CSS.
const SLOTS: usize = 100;

fn beat_class(s: Status) -> &'static str {
    match s {
        Status::Up => "beat up",
        Status::Down => "beat down",
        Status::Pending => "beat pending",
        Status::Maintenance => "beat maintenance",
    }
}

/// `beats`: oldest first. `small`: compact height for lists.
#[component]
pub fn HeartbeatBar(#[prop(into)] beats: Signal<Vec<Heartbeat>>, #[prop(optional)] small: bool) -> impl IntoView {
    view! {
        <div class="hp-bar" class:hp-small=small>
            {move || {
                beats.with(|b| {
                    let pad = SLOTS.saturating_sub(b.len());
                    let empty = (0..pad).map(|_| view! { <div class="beat empty"></div> }.into_any());
                    let full = b.iter().rev().take(SLOTS).rev().map(|hb| {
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
    }
}
