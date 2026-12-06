//! Live updates over `/api/ws` with automatic reconnect. OWNER: web-core agent.
use futures::StreamExt;
use gloo_net::websocket::Message;
use gloo_net::websocket::futures::WebSocket;
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;
use ruptime_core::LiveEvent;

use crate::state;

fn ws_url() -> Option<String> {
    let loc = web_sys::window()?.location();
    let scheme = if loc.protocol().ok()? == "https:" {
        "wss"
    } else {
        "ws"
    };
    Some(format!("{scheme}://{}/api/ws", loc.host().ok()?))
}

/// Spawn the socket loop. Reconnects with backoff (1s doubling to 30s) and reloads the snapshot after a reconnect.
pub fn start() {
    leptos::task::spawn_local(async {
        let Some(url) = ws_url() else { return };
        let mut delay = 1_000u32;
        let mut first = true;
        loop {
            if let Ok(mut socket) = WebSocket::open(&url) {
                state::app().ws_connected.set(true);
                if !first {
                    // Catch up on beats missed while disconnected.
                    leptos::task::spawn_local(state::reload());
                }
                first = false;
                while let Some(msg) = socket.next().await {
                    let Ok(msg) = msg else { break };
                    delay = 1_000;
                    let text = match msg {
                        Message::Text(t) => t,
                        Message::Bytes(b) => String::from_utf8_lossy(&b).into_owned(),
                    };
                    if let Ok(ev) = serde_json::from_str::<LiveEvent>(&text) {
                        state::apply(ev);
                    }
                }
            }
            state::app().ws_connected.set(false);
            TimeoutFuture::new(delay).await;
            delay = (delay * 2).min(30_000);
        }
    });
}
