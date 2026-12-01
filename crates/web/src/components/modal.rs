//! Generic modal dialog. Renders while `show` is true; backdrop click and the close button set it false.
use leptos::prelude::*;

use super::icons::Icon;
use crate::i18n::t;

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
    let class = format!("modal {class}");
    move || {
        show.get().then(|| {
            view! {
                <div class="modal-backdrop" on:click=move |_| show.set(false)>
                    <div class=class.clone() role="dialog" aria-modal="true" on:click=|e| e.stop_propagation()
                        on:keydown=move |e| if e.key() == "Escape" { show.set(false) }>
                        <div class="modal-header">
                            <h5>{move || title.get()}</h5>
                            <button type="button" class="btn-icon" title=move || t("Close") on:click=move |_| show.set(false)>
                                <Icon name="x"/>
                            </button>
                        </div>
                        <div class="modal-body">{children.with_value(|c| c())}</div>
                        {footer.with_value(|f| f.as_ref().map(|f| view! { <div class="modal-footer">{f()}</div> }))}
                    </div>
                </div>
            }
        })
    }
}
