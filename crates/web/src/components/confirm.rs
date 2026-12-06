//! Modal confirm dialog (replaces browser `confirm()`). `<ConfirmHost/>` is mounted once in main.rs.
//!
//! ```ignore
//! if confirm(t("deleteMonitorMsg")).await { ... }
//! if confirm_with(ConfirmOpts { title: t("Delete"), message, yes: t("Yes"), danger: true }).await { ... }
//! ```
use std::cell::RefCell;

use futures::channel::oneshot;
use leptos::prelude::*;

use super::modal::DialogBox;
use crate::i18n::t;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct ConfirmOpts {
    /// Empty = "Confirm".
    pub title: String,
    pub message: String,
    /// Empty = "Yes".
    pub yes: String,
    /// Red confirm button.
    pub danger: bool,
    /// Label of an optional checkbox under the message (empty = none); read the answer with `confirm_checkbox`.
    pub checkbox: String,
}

thread_local! {
    static OPEN: RwSignal<Option<ConfirmOpts>> = RwSignal::new(None);
    static REPLY: RefCell<Option<oneshot::Sender<bool>>> = const { RefCell::new(None) };
    static CHECKED: RwSignal<bool> = RwSignal::new(false);
}

fn checked() -> RwSignal<bool> {
    CHECKED.with(|c| *c)
}

fn open() -> RwSignal<Option<ConfirmOpts>> {
    OPEN.with(|o| *o)
}

pub(crate) fn init() {
    let _ = open();
    let _ = checked();
}

/// Like `confirm_with` for a dialog with `opts.checkbox`: `None` = declined, `Some(ticked)` = confirmed.
pub async fn confirm_checkbox(opts: ConfirmOpts) -> Option<bool> {
    confirm_with(opts).await.then(|| checked().get_untracked())
}

/// Ask a yes/no question with a red "Yes" button. Resolves to `true` on Yes.
pub async fn confirm(message: impl Into<String>) -> bool {
    confirm_with(ConfirmOpts {
        message: message.into(),
        danger: true,
        ..Default::default()
    })
    .await
}

pub async fn confirm_with(opts: ConfirmOpts) -> bool {
    let (tx, rx) = oneshot::channel();
    // A pending dialog is answered "no" when a new one opens.
    if let Some(old) = REPLY.with(|r| r.replace(Some(tx))) {
        let _ = old.send(false);
    }
    checked().set(false);
    open().set(Some(opts));
    rx.await.unwrap_or(false)
}

fn answer(yes: bool) {
    open().set(None);
    if let Some(tx) = REPLY.with(|r| r.borrow_mut().take()) {
        let _ = tx.send(yes);
    }
}

#[component]
pub fn ConfirmHost() -> impl IntoView {
    move || {
        open().get().map(|o| {
            let title = if o.title.is_empty() { t("Confirm") } else { o.title.clone() };
            let yes = if o.yes.is_empty() { t("Yes") } else { o.yes.clone() };
            view! {
                <DialogBox on_close=move || answer(false)>
                    <div class="modal-header"><h5>{title}</h5></div>
                    <div class="modal-body">
                        {o.message.clone()}
                        {(!o.checkbox.is_empty()).then(|| view! {
                            <div class="form-check mt-2">
                                <input id="confirm-checkbox" type="checkbox" class="form-check-input"
                                    on:change=move |e| checked().set(event_target_checked(&e))/>
                                <label class="form-check-label" for="confirm-checkbox">{o.checkbox.clone()}</label>
                            </div>
                        })}
                    </div>
                    <div class="modal-footer">
                        <button type="button" class="btn" class:btn-danger=o.danger class:btn-primary=!o.danger
                            autofocus on:click=move |_| answer(true)>{yes}</button>
                        <button type="button" class="btn btn-secondary" on:click=move |_| answer(false)>{t("No")}</button>
                    </div>
                </DialogBox>
            }
        })
    }
}
