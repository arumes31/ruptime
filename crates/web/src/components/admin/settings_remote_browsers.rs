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
        <div class="form-text mb-3">{move || t("remoteBrowserCdpHelp")}</div>
    }
    .into_any()
}

#[component]
pub fn RemoteBrowsersSettings() -> impl IntoView {
    view! {
        <CrudList endpoint="/api/remote-browsers" test_endpoint="/api/remote-browsers/test"
            description="remoteBrowsersDescription"
            empty="noRemoteBrowsers"
            add_label="Add a Remote Browser"
            delete_msg="deleteRemoteBrowserMessage"
            new_item=RemoteBrowser::default
            form=form/>
    }
}
