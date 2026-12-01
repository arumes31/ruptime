//! Settings > Docker Hosts (upstream components/settings/Docker.vue + DockerHostDialog.vue). OWNER: web-admin agent.
use super::common::{options, static_options};
use super::crud::{CrudItem, CrudList, text_input};
use crate::i18n::t;
use leptos::prelude::*;
use ruptime_core::DockerHost;

impl CrudItem for DockerHost {
    fn id(&self) -> i64 {
        self.id
    }
    fn label(&self) -> String {
        format!("{} ({})", self.name, self.docker_daemon)
    }
}

fn form(edit: RwSignal<DockerHost>) -> AnyView {
    view! {
        {text_input(edit, "docker-name", "Friendly Name", "text", |d| d.name.clone(), |d, v| d.name = v)}
        <div class="mb-3">
            <label for="docker-type" class="form-label">{move || t("Connection Type")}</label>
            <select id="docker-type" class="form-select" prop:value=move || edit.with(|d| d.docker_type.clone())
                on:change=move |ev| edit.update(|d| d.docker_type = event_target_value(&ev))>
                {options(static_options(&[("socket", "socket"), ("tcp", "tcp")]), Signal::derive(move || edit.with(|d| d.docker_type.clone())))}
            </select>
        </div>
        {text_input(edit, "docker-daemon", "Docker Daemon", "text", |d| d.docker_daemon.clone(), |d, v| d.docker_daemon = v)}
        <div class="form-text mb-3">
            {move || t("Examples: ")}
            {move || if edit.with(|d| d.docker_type == "socket") {
                {move || t("/var/run/docker.sock, //./pipe/docker_engine")}
            } else {
                {move || t("tcp://localhost:2375, http://localhost:2375, https://localhost:2376")}
            }}
        </div>
    }
    .into_any()
}

#[component]
pub fn DockerSettings() -> impl IntoView {
    view! {
        <CrudList endpoint="/api/docker-hosts" test_endpoint="/api/docker-hosts/test"
            description="Docker hosts let monitors check the state of containers."
            empty="Not Available. Set Up a Docker Host First."
            add_label="Setup Docker Host"
            delete_msg="Are you sure want to delete this docker host for all monitors?"
            new_item=|| DockerHost { docker_type: "socket".into(), docker_daemon: "/var/run/docker.sock".into(), ..Default::default() }
            form=form/>
    }
}
