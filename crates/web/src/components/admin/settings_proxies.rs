//! Settings > Proxies (upstream components/settings/Proxies.vue + ProxyDialog.vue). OWNER: web-admin agent.
use super::common::options;
use super::crud::{CrudItem, CrudList, text_input};
use crate::i18n::t;
use leptos::prelude::*;
use ruptime_core::Proxy;
use serde_json::Value;

impl CrudItem for Proxy {
    fn id(&self) -> i64 {
        self.id
    }
    fn label(&self) -> String {
        let mut label = format!("{}://{}:{}", self.protocol, self.host, self.port);
        if self.is_default {
            label += &format!(" ({})", t("Default"));
        }
        if !self.active {
            label += &format!(" ({})", t("Disabled"));
        }
        label
    }
    /// `apply_existing` is skip_serializing on the DTO, so it is added by hand.
    fn body(&self) -> Value {
        let mut v = serde_json::to_value(self).unwrap_or(Value::Null);
        if let Value::Object(m) = &mut v {
            m.insert("apply_existing".into(), self.apply_existing.into());
        }
        v
    }
}

fn check(
    edit: RwSignal<Proxy>,
    id: &'static str,
    label: &'static str,
    get: fn(&Proxy) -> bool,
    set: fn(&mut Proxy, bool),
) -> impl IntoView {
    view! {
        <div class="mb-3 form-check">
            <input id=id type="checkbox" class="form-check-input" prop:checked=move || edit.with(get)
                on:change=move |ev| edit.update(|p| set(p, event_target_checked(&ev)))/>
            <label for=id class="form-check-label">{move || t(label)}</label>
        </div>
    }
}

fn form(edit: RwSignal<Proxy>) -> AnyView {
    view! {
        <div class="mb-3">
            <label for="proxy-protocol" class="form-label">{move || t("Proxy Protocol")}</label>
            <select id="proxy-protocol" class="form-select" prop:value=move || edit.with(|p| p.protocol.clone())
                on:change=move |ev| edit.update(|p| p.protocol = event_target_value(&ev))>
                {options([("https", "HTTPS"), ("http", "HTTP"), ("socks", "SOCKS"), ("socks5", "SOCKS v5"), ("socks5h", "SOCKS v5 (+DNS)"), ("socks4", "SOCKS v4")]
                        .iter().map(|(v, l)| ((*v).to_string(), (*l).to_string())).collect(),
                    Signal::derive(move || edit.with(|p| p.protocol.clone())))}
            </select>
        </div>
        {text_input(edit, "proxy-host", "Proxy Server", "text", |p| p.host.clone(), |p, v| p.host = v)}
        <div class="mb-3">
            <label for="proxy-port" class="form-label">{move || t("Port")}</label>
            <input id="proxy-port" type="number" class="form-control" required min="1" max="65535"
                prop:value=move || edit.with(|p| p.port.to_string())
                on:input=move |ev| edit.update(|p| p.port = event_target_value(&ev).parse().unwrap_or(0))/>
        </div>
        {check(edit, "mark-auth", "Proxy server has authentication", |p| p.auth, |p, v| p.auth = v)}
        <Show when=move || edit.with(|p| p.auth)>
            {text_input(edit, "proxy-username", "User", "text", |p| p.username.clone().unwrap_or_default(), |p, v| p.username = Some(v))}
            {text_input(edit, "proxy-password", "Password", "password", |p| p.password.clone().unwrap_or_default(), |p, v| p.password = Some(v))}
        </Show>
        <div class="mb-3 form-check form-switch">
            <input id="mark-active" type="checkbox" class="form-check-input" prop:checked=move || edit.with(|p| p.active)
                on:change=move |ev| edit.update(|p| p.active = event_target_checked(&ev))/>
            <label for="mark-active" class="form-check-label">{move || t("enabled")}</label>
            <div class="form-text">{move || t("enableProxyDescription")}</div>
        </div>
        {check(edit, "mark-default", "setAsDefault", |p| p.is_default, |p, v| p.is_default = v)}
        <div class="form-text mb-3">{move || t("setAsDefaultProxyDescription")}</div>
        {check(edit, "apply-existing", "Apply on all existing monitors", |p| p.apply_existing, |p, v| p.apply_existing = v)}
    }
    .into_any()
}

#[component]
pub fn ProxiesSettings() -> impl IntoView {
    view! {
        <CrudList endpoint="/api/proxies"
            description="proxyDescription"
            empty="Not available, please setup."
            add_label="Setup Proxy"
            delete_msg="deleteProxyMsg"
            new_item=|| Proxy { protocol: "https".into(), port: 8080, ..Default::default() }
            form=form/>
    }
}
