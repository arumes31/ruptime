//! Generic modal dialog on the native `<dialog>` element (`showModal()`), so the browser moves focus
//! inside on open, keeps Tab inside, and Escape closes it. Focus returns to the opener on close.
use leptos::html;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

use super::icons::Icon;
use crate::i18n::t;

/// Native modal box shared by `Modal` and the confirm dialog. Mount it only while open;
/// Escape or a click on the backdrop calls `on_close`.
#[component]
pub fn DialogBox(
    #[prop(into)] on_close: Callback<()>,
    #[prop(optional, into)] class: String,
    children: Children,
) -> impl IntoView {
    let node = NodeRef::<html::Dialog>::new();
    // Element focused before opening, refocused when the dialog goes away.
    let opener = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.active_element())
        .and_then(|e| e.dyn_into::<web_sys::HtmlElement>().ok());
    let opener = StoredValue::new_local(opener);
    Effect::new(move |_| {
        if let Some(d) = node.get()
            && !d.open()
        {
            let _ = d.show_modal();
        }
    });
    on_cleanup(move || {
        if let Some(Some(el)) = opener.try_get_value() {
            let _ = el.focus();
        }
    });
    view! {
        <dialog node_ref=node class=format!("modal {class}")
            on:cancel=move |e: leptos::ev::Event| { e.prevent_default(); on_close.run(()); }
            on:click=move |e| if e.target() == e.current_target() { on_close.run(()) }>
            <div class="modal-inner">{children()}</div>
        </dialog>
    }
}

#[component]
pub fn Modal(
    show: RwSignal<bool>,
    #[prop(into)] title: Signal<String>,
    children: ChildrenFn,
    /// Buttons for the footer (optional).
    #[prop(optional)]
    footer: Option<ChildrenFn>,
    /// Extra CSS class for the dialog box, e.g. "modal-lg".
    #[prop(optional, into)]
    class: String,
) -> impl IntoView {
    let children = StoredValue::new(children);
    let footer = StoredValue::new(footer);
    let class = StoredValue::new(class);
    move || {
        show.get().then(|| {
            view! {
                <DialogBox on_close=move || show.set(false) class=class.get_value()>
                    <div class="modal-header">
                        <h5>{move || title.get()}</h5>
                        <button type="button" class="btn-icon" title=move || t("Close") on:click=move |_| show.set(false)>
                            <Icon name="x"/>
                        </button>
                    </div>
                    <div class="modal-body">{children.with_value(|c| c())}</div>
                    {footer.with_value(|f| f.as_ref().map(|f| view! { <div class="modal-footer">{f()}</div> }))}
                </DialogBox>
            }
        })
    }
}
