//! Settings > Remote Browsers (upstream components/settings/RemoteBrowsers.vue + RemoteBrowserDialog.vue).
//! OWNER: web-admin agent.
use super::crud::{CrudItem, CrudList, text_input};
use crate::i18n::t;
use leptos::prelude::*;
use ruptime_core::RemoteBrowser;

impl CrudItem for RemoteBrowser {
    fn id(&self) -> i64 {
        self.id
    }
    fn label(&self) -> String {
        self.name.clone()
    }
}

fn form(edit: RwSignal<RemoteBrowser>) -> AnyView {
    view! {
        {text_input(edit, "remote-browser-name", "Friendly Name", "text", |b| b.name.clone(), |b, v| b.name = v)}
        {text_input(edit, "remote-browser-url", "URL", "text", |b| b.url.clone(), |b, v| b.url = v)}
        <div class="form-text mb-3">{move || t("Example: ws://chrome.browserless.io/playwright?token=YOUR-API-TOKEN")}</div>
    }
    .into_any()
}

#[component]
pub fn RemoteBrowsersSettings() -> impl IntoView {
    view! {
        <CrudList endpoint="/api/remote-browsers" test_endpoint="/api/remote-browsers/test"
            description="Remote Browsers are an alternative to running Chromium locally. Set up with a service like browserless.io or connect to your own"
            empty="No remote browsers configured."
            add_label="Add a Remote Browser"
            delete_msg="Are you sure want to delete this Remote Browser for all monitors?"
            new_item=RemoteBrowser::default
            form=form/>
    }
}
