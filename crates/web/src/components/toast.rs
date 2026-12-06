//! Toast notifications. `toast_success` / `toast_error` work from anywhere (components, async tasks).
//! `<ToastHost/>` is mounted once in main.rs.
use gloo_timers::future::TimeoutFuture;
use leptos::prelude::*;

use super::icons::Icon;
use crate::i18n::t;

#[derive(Clone, PartialEq)]
struct Toast {
    id: u64,
    /// "toast-ok" | "toast-err" | "toast-info"
    class: &'static str,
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

/// Lifetime of a toast from the stored setting (upstream getToastSuccessTimeout / getToastErrorTimeout):
/// milliseconds, `None` = stays until closed (-1, as upstream; 0 behaves the same in upstream's toast library).
pub fn timeout_ms(stored: Option<&str>, default: i64) -> Option<u32> {
    let ms = stored
        .and_then(|s| s.trim().parse::<i64>().ok())
        .unwrap_or(default);
    u32::try_from(ms).ok().filter(|ms| *ms > 0)
}

fn push(class: &'static str, msg: String) {
    let id = NEXT.with(|n| n.replace(n.get() + 1));
    toasts().update(|v| v.push(Toast { id, class, msg }));
    // Settings > Notifications writes these localStorage keys; upstream defaults: success 20 s, errors stay.
    let (key, default) = if class == "toast-err" {
        ("toastErrorTimeout", -1)
    } else {
        ("toastSuccessTimeout", 20_000)
    };
    if let Some(ms) = timeout_ms(crate::state::local_get(key).as_deref(), default) {
        leptos::task::spawn_local(async move {
            TimeoutFuture::new(ms).await;
            dismiss(id);
        });
    }
}

fn dismiss(id: u64) {
    toasts().update(|v| v.retain(|t| t.id != id));
}

pub fn toast_success(msg: impl Into<String>) {
    push("toast-ok", msg.into());
}

pub fn toast_error(msg: impl Into<String>) {
    push("toast-err", msg.into());
}

/// Neutral toast (upstream's plain `toast()`), e.g. a monitor going into maintenance.
pub fn toast_info(msg: impl Into<String>) {
    push("toast-info", msg.into());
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
                <div class=format!("toast {}", toast.class) role="status">
                    <span class="toast-msg">{toast.msg.clone()}</span>
                    <button type="button" class="btn-icon" title=move || t("Close") on:click=move |_| dismiss(toast.id)>
                        <Icon name="x"/>
                    </button>
                </div>
            </For>
            <Show when=move || toasts().with(|v| v.len() > 1)>
                <button type="button" class="btn btn-normal clear-all-toast-btn" title=move || t("Clear")
                    on:click=move |_| toasts().set(Vec::new())><Icon name="x"/></button>
            </Show>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::timeout_ms;

    #[test]
    fn timeouts_like_upstream() {
        assert_eq!(timeout_ms(None, 20_000), Some(20_000));
        assert_eq!(timeout_ms(None, -1), None);
        assert_eq!(timeout_ms(Some("5000"), -1), Some(5000));
        assert_eq!(timeout_ms(Some("-1"), 20_000), None);
        assert_eq!(timeout_ms(Some("abc"), 20_000), Some(20_000));
        assert_eq!(timeout_ms(Some("0"), 20_000), None);
    }
}
