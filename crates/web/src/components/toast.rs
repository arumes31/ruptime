//! Toast notifications. `toast_success` / `toast_error` work from anywhere (components, async tasks).
//! `<ToastHost/>` is mounted once in main.rs.
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;

use super::icons::Icon;
use crate::i18n::t;

#[derive(Clone, PartialEq)]
struct Toast {
    id: u64,
    ok: bool,
    msg: String,
}

thread_local! {
    // Created from main() before mount (no reactive owner).
    static TOASTS: RwSignal<Vec<Toast>> = RwSignal::new(Vec::new());
    static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
}

fn toasts() -> RwSignal<Vec<Toast>> {
    TOASTS.with(|t| *t)
}

fn push(ok: bool, msg: String) {
    let id = NEXT.with(|n| n.replace(n.get() + 1));
    toasts().update(|v| v.push(Toast { id, ok, msg }));
    // Upstream defaults: success 20 s, errors stay until closed (we close them after 60 s).
    let ms = if ok { 20_000 } else { 60_000 };
    leptos::task::spawn_local(async move {
        TimeoutFuture::new(ms).await;
        dismiss(id);
    });
}

fn dismiss(id: u64) {
    toasts().update(|v| v.retain(|t| t.id != id));
}

pub fn toast_success(msg: impl Into<String>) {
    push(true, msg.into());
}

pub fn toast_error(msg: impl Into<String>) {
    push(false, msg.into());
}

/// Show `Ok` as success (with `ok_msg`) or `Err` as error. Returns the result for chaining.
pub fn toast_result<T>(r: Result<T, String>, ok_msg: &str) -> Result<T, String> {
    match &r {
        Ok(_) => toast_success(ok_msg.to_string()),
        Err(e) => toast_error(e.clone()),
    }
    r
}

pub(crate) fn init() {
    let _ = toasts();
}

#[component]
pub fn ToastHost() -> impl IntoView {
    view! {
        <div class="toast-host" aria-live="polite">
            <For each=move || toasts().get() key=|t| t.id let:toast>
                <div class="toast" class:toast-ok=toast.ok class:toast-err=!toast.ok role="status">
                    <span class="toast-msg">{toast.msg.clone()}</span>
                    <button type="button" class="btn-icon" title=move || t("Close") on:click=move |_| dismiss(toast.id)>
                        <Icon name="x"/>
                    </button>
                </div>
            </For>
        </div>
    }
}
