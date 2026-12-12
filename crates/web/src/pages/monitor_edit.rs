//! Add / edit / clone a monitor (upstream pages/EditMonitor.vue). OWNER: web-core agent.
use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::hooks::{use_location, use_navigate, use_params_map};
use ruptime_core::{
    DockerHost, JsonMap, Monitor, MonitorTag, MonitorTypeInfo, Notification, Proxy, RemoteBrowser,
};
use serde_json::Value;

use super::dashboard::DashboardShell;
use crate::components::admin::settings_docker::DockerSettings;
use crate::components::admin::settings_proxies::ProxiesSettings;
use crate::components::admin::settings_remote_browsers::RemoteBrowsersSettings;
use crate::components::conditions::ConditionsEditor;
use crate::components::confirm::confirm_with;
use crate::components::field_form::{FieldForm, apply_defaults, validate};
use crate::components::icons::Icon;
use crate::components::modal::Modal;
use crate::components::notification_dialog::NotificationDialog;
use crate::components::tags::TagPicker;
use crate::components::toast::{toast_error, toast_success};
use crate::i18n::{t, tf};
use crate::{api, state};

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Add,
    Edit(i64),
    Clone(i64),
}

/// Type groups and order as in upstream's type <select>; ids the server reports but not listed here go to "Other".
const TYPE_GROUPS: &[(&str, &[&str])] = &[
    (
        "General Monitor Type",
        &[
            "http",
            "keyword",
            "port",
            "ping",
            "dns",
            "docker",
            "system-service",
            "pm2",
            "real-browser",
            "websocket-upgrade",
            "sftp",
        ],
    ),
    ("monitorTypeSpecial", &["group"]),
    ("Passive Monitor Type", &["push", "manual"]),
    (
        "Specific Monitor Type",
        &[
            "globalping",
            "grpc-keyword",
            "json-query",
            "kafka-producer",
            "mqtt",
            "ntp",
            "rabbitmq",
            "sip-options",
            "smtp",
            "snmp",
            "tailscale-ping",
        ],
    ),
    (
        "monitorTypeDatabase",
        &[
            "sqlserver",
            "mongodb",
            "mysql",
            "oracledb",
            "postgres",
            "radius",
            "redis",
        ],
    ),
    ("monitorTypeGameServer", &["gamedig", "steam"]),
];

/// Types upstream hides when the server runs in a container.
const NOT_IN_CONTAINER: &[&str] = &["system-service", "tailscale-ping"];

/// Group the server's types for the select: (group label key, types in upstream order).
fn group_types(
    types: &[MonitorTypeInfo],
    is_container: bool,
) -> Vec<(&'static str, Vec<MonitorTypeInfo>)> {
    let types: Vec<MonitorTypeInfo> = types
        .iter()
        .filter(|t| !(is_container && NOT_IN_CONTAINER.contains(&t.id.as_str())))
        .cloned()
        .collect();
    let find = |id: &str| types.iter().find(|t| t.id == id).cloned();
    let mut out: Vec<(&'static str, Vec<MonitorTypeInfo>)> = TYPE_GROUPS
        .iter()
        .map(|(label, ids)| {
            (
                *label,
                ids.iter().filter_map(|id| find(id)).collect::<Vec<_>>(),
            )
        })
        .filter(|(_, v)| !v.is_empty())
        .collect();
    let known = |id: &str| TYPE_GROUPS.iter().any(|(_, ids)| ids.contains(&id));
    let other: Vec<MonitorTypeInfo> = types.iter().filter(|t| !known(&t.id)).cloned().collect();
    if !other.is_empty() {
        out.push(("Other", other));
    }
    out
}

/// Upstream `TYPES_WITH_DOMAIN_EXPIRY_SUPPORT_VIA_FIELD` keys.
const DOMAIN_EXPIRY_TYPES: &[&str] = &[
    "http",
    "keyword",
    "json-query",
    "real-browser",
    "websocket-upgrade",
    "port",
    "ping",
    "grpc-keyword",
    "dns",
    "smtp",
    "snmp",
    "gamedig",
    "steam",
    "mqtt",
    "radius",
    "tailscale-ping",
    "sip-options",
];
const DOMAIN_EXPIRY_KEY: &str = "domainExpiryNotification";
/// Config key of the PM2 type's process name field.
const PM2_KEY: &str = "systemServiceName";

/// Which HTTP options the form shows: (ignore TLS errors, certificate expiry + accepted status codes + proxy).
/// `has_url`: the type has the `url` common field; globalping keeps its target in the config instead and is
/// HTTP only for subtype "http". A real browser validates certificates itself and has no status code list;
/// redis honours "ignore TLS" for `rediss://`.
fn http_options(kind: &str, has_url: bool, subtype: &str) -> (bool, bool) {
    let http = has_url || (kind == "globalping" && subtype == "http");
    let checks_http = http && kind != "real-browser";
    (checks_http || kind == "redis", checks_http)
}

/// Label of a proxy in the select; inactive ones are marked (they are skipped by checks).
fn proxy_label(p: &Proxy) -> String {
    let base = format!("{}://{}:{}", p.protocol, p.host, p.port);
    if p.active {
        base
    } else {
        format!("{base} ({})", t("Disabled").to_lowercase())
    }
}

/// Text for a failed `/api/check-domain` response: the translated key with `{name}` placeholders from `meta`.
fn domain_check_reason(res: &Value) -> Option<String> {
    if res.get("ok").and_then(Value::as_bool) != Some(false) {
        return None;
    }
    let mut text = t(res.get("msg").and_then(Value::as_str).unwrap_or_default());
    if let Some(meta) = res.get("meta").and_then(Value::as_object) {
        for (k, v) in meta {
            text = text.replace(&format!("{{{k}}}"), v.as_str().unwrap_or_default());
        }
    }
    Some(text)
}

/// Upstream defaultValueList: (url, accepted status codes) for http-like and websocket-upgrade types.
const HTTP_DEFAULTS: (&str, &str) = ("https://", "200-299");
const WS_DEFAULTS: (&str, &str) = ("wss://", "1000");

/// Apply upstream's per-type defaults when the type changes (EditMonitor.vue `monitor.type` watcher):
/// url and accepted status codes for http/websocket, port, timeout, interval, push token, cleared
/// conditions, and config defaults (a value equal to the old type's default is replaced, like
/// upstream's connection string templates).
fn on_type_change(
    m: &mut Monitor,
    old: Option<&MonitorTypeInfo>,
    info: Option<&MonitorTypeInfo>,
    changed: bool,
) {
    let swap = |m: &mut Monitor, from: (&str, &str), to: (&str, &str)| {
        if m.url.as_deref().is_none_or(|u| u.is_empty() || u == from.0) {
            m.url = Some(to.0.to_string());
        }
        if m.accepted_statuscodes.is_empty() || m.accepted_statuscodes == [from.1] {
            m.accepted_statuscodes = vec![to.1.to_string()];
        }
    };
    match m.kind.as_str() {
        "websocket-upgrade" => swap(m, HTTP_DEFAULTS, WS_DEFAULTS),
        "http" | "keyword" | "real-browser" => swap(m, WS_DEFAULTS, HTTP_DEFAULTS),
        _ => {}
    }
    if changed {
        m.conditions = Value::Array(vec![]);
    }
    if m.kind == "push" && m.push_token.as_deref().is_none_or(str::is_empty) {
        m.push_token = new_push_token();
    }
    if m.kind == "ntp" && changed {
        m.interval = 300;
    }
    if matches!(m.port, None | Some(53 | 1812 | 123 | 22 | 161)) {
        m.port = match m.kind.as_str() {
            "dns" => Some(53),
            "radius" => Some(1812),
            "snmp" => Some(161),
            "ntp" => Some(123),
            "sftp" => Some(22),
            _ => None,
        };
    }
    if changed {
        m.timeout = match m.kind.as_str() {
            "snmp" => 5.0,
            "ping" => 10.0,
            "kafka-producer" => 1.0,
            _ => 48.0,
        };
    }
    if let Some(info) = info {
        for f in &info.fields {
            let old_default = old
                .and_then(|o| o.fields.iter().find(|of| of.key == f.key))
                .and_then(|of| of.default.as_ref());
            if let (Some(new), Some(old_default)) = (&f.default, old_default)
                && m.config.get(&f.key) == Some(old_default)
            {
                m.config.insert(f.key.clone(), new.clone());
            }
        }
        apply_defaults(&info.fields, &mut m.config);
    }
}

/// Random alphanumeric secret from the browser CSPRNG (upstream genSecret). None if the CSPRNG is unavailable.
fn gen_secret(len: usize) -> Option<String> {
    const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let crypto = web_sys::window()?.crypto().ok()?;
    let mut out = String::with_capacity(len);
    let mut buf = [0u8; 64];
    while out.len() < len {
        crypto.get_random_values_with_u8_array(&mut buf).ok()?;
        // 248 = 4 * 62: drop bytes above it so every char is equally likely.
        out.extend(
            buf.iter()
                .filter(|b| **b < 248)
                .map(|b| CHARS[usize::from(*b) % CHARS.len()] as char),
        );
    }
    out.truncate(len);
    Some(out)
}

fn new_push_token() -> Option<String> {
    let token = gen_secret(32);
    if token.is_none() {
        toast_error(t(
            "Cannot generate a push token: browser crypto unavailable",
        ));
    }
    token
}

/// Parse "200-299, 404" into the accepted status code list.
pub fn parse_codes(s: &str) -> Vec<String> {
    s.split([',', ' '])
        .map(str::trim)
        .filter(|c| !c.is_empty())
        .map(str::to_string)
        .collect()
}

#[component]
pub fn MonitorEdit() -> impl IntoView {
    let params = use_params_map();
    let path = use_location().pathname;
    let mode = Memo::new(move |_| {
        let id = params.with(|p| p.get("id").and_then(|v| v.parse::<i64>().ok()));
        match (path.with(|p| p.starts_with("/clone/")), id) {
            (true, Some(id)) => Mode::Clone(id),
            (false, Some(id)) => Mode::Edit(id),
            _ => Mode::Add,
        }
    });
    view! {
        <DashboardShell>
            {move || { let mode = mode.get(); view! { <EditForm mode=mode/> } }}
        </DashboardShell>
    }
}

#[component]
fn EditForm(mode: Mode) -> impl IntoView {
    let s = state::app();
    let navigate = use_navigate();
    let form = RwSignal::new(None::<Monitor>);
    let config = RwSignal::new(JsonMap::new());
    let tags = RwSignal::new(Vec::<MonitorTag>::new());
    let conditions = RwSignal::new(Value::Array(vec![]));
    let codes_text = RwSignal::new(String::new());
    let proxies = RwSignal::new(Vec::<Proxy>::new());
    let docker_hosts = RwSignal::new(Vec::<DockerHost>::new());
    let browsers = RwSignal::new(Vec::<RemoteBrowser>::new());
    let processing = RwSignal::new(false);
    let original_intervals = StoredValue::new((0, 0));

    let load = move |m: Monitor| {
        config.set(m.config.clone());
        tags.set(m.tags.clone());
        conditions.set(if m.conditions.is_array() {
            m.conditions.clone()
        } else {
            Value::Array(vec![])
        });
        codes_text.set(m.accepted_statuscodes.join(", "));
        original_intervals.set_value((m.interval, m.retry_interval));
        form.set(Some(m));
    };

    // Proxies, Docker hosts and remote browsers for the selects; refetched when one of their dialogs closes.
    let load_lists = move || async move {
        let (p, d, b) = futures::join!(
            api::get::<Vec<Proxy>>("/api/proxies"),
            api::get::<Vec<DockerHost>>("/api/docker-hosts"),
            api::get::<Vec<RemoteBrowser>>("/api/remote-browsers"),
        );
        proxies.set(p.unwrap_or_default());
        docker_hosts.set(d.unwrap_or_default());
        browsers.set(b.unwrap_or_default());
    };
    leptos::task::spawn_local(async move {
        load_lists().await;
        let default_proxy =
            proxies.with_untracked(|p| p.iter().find(|p| p.is_default).map(|p| p.id));
        match mode {
            Mode::Add => {
                let mut m = Monitor {
                    proxy_id: default_proxy,
                    ..Default::default()
                };
                // Upstream enables domain expiry for new monitors.
                m.config.insert(DOMAIN_EXPIRY_KEY.into(), Value::Bool(true));
                m.notification_ids = s
                    .notifications
                    .with_untracked(|n| n.iter().filter(|n| n.is_default).map(|n| n.id).collect());
                let info = s.type_info(&m.kind);
                on_type_change(&mut m, None, info.as_ref(), false);
                original_intervals.set_value((-1, -1));
                load(m);
            }
            Mode::Edit(id) | Mode::Clone(id) => {
                match api::get::<Monitor>(&format!("/api/monitors/{id}")).await {
                    Ok(mut m) => {
                        if matches!(mode, Mode::Clone(_)) {
                            m.id = 0;
                            m.name = tf("cloneOf", &[&m.name]);
                            m.push_token = None;
                            m.created_at = None;
                            for tag in &mut m.tags {
                                tag.id = 0;
                                tag.monitor_id = 0;
                            }
                            let info = s.type_info(&m.kind);
                            on_type_change(&mut m, None, info.as_ref(), false);
                        }
                        load(m);
                    }
                    Err(e) => toast_error(e),
                }
            }
        }
    });

    let kind =
        Memo::new(move |_| form.with(|m| m.as_ref().map(|m| m.kind.clone()).unwrap_or_default()));
    let info = Memo::new(move |_| {
        s.monitor_types
            .with(|ts| ts.iter().find(|t| t.id == kind.get()).cloned())
    });
    // Types may arrive after the form (first load): fill in missing defaults once they do. New monitors only:
    // an existing config is never changed behind the user's back (type changes go through on_type_change).
    Effect::new(move |_| {
        if let Some(i) = info.get()
            && mode == Mode::Add
            && form.with_untracked(Option::is_some)
        {
            config.update(|c| apply_defaults(&i.fields, c));
        }
    });
    let has =
        move |c: &str| info.with(|i| i.as_ref().is_some_and(|i| i.common.iter().any(|x| x == c)));
    let fields = Signal::derive(move || {
        info.with(|i| i.as_ref().map(|i| i.fields.clone()).unwrap_or_default())
    });
    let subtype = Memo::new(move |_| {
        config.with(|c| {
            c.get("subtype")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
    });
    let tls = move || http_options(&kind.get(), has("url"), &subtype.get());

    // Dialogs that keep the unsaved monitor: they render outside the monitor <form>.
    let show_notification = RwSignal::new(false);
    let editing_notification = RwSignal::new(None::<Notification>);
    let show_proxies = RwSignal::new(false);
    let show_docker = RwSignal::new(false);
    let show_browsers = RwSignal::new(false);
    let show_group = RwSignal::new(false);
    let group_name = RwSignal::new(String::new());
    Effect::new(move |prev: Option<bool>| {
        let open = show_proxies.get() || show_docker.get() || show_browsers.get();
        if prev == Some(true) && !open {
            leptos::task::spawn_local(load_lists());
        }
        open
    });
    let create_group = move || {
        let name = group_name.get_untracked().trim().to_string();
        if name.is_empty() {
            return;
        }
        let group = Monitor {
            kind: "group".into(),
            name,
            ..Default::default()
        };
        leptos::task::spawn_local(async move {
            match api::post::<_, Monitor>("/api/monitors", &group).await {
                Ok(g) => {
                    let gid = g.id;
                    s.monitors.update(|ms| {
                        ms.insert(gid, g);
                    });
                    form.update(|m| {
                        if let Some(m) = m {
                            m.parent_id = Some(gid);
                        }
                    });
                    group_name.set(String::new());
                    show_group.set(false);
                }
                Err(e) => toast_error(e),
            }
        });
    };

    // PM2: running processes to pick from (free text stays possible in the field below).
    let pm2 = RwSignal::new(Vec::<String>::new());
    let pm2_loading = RwSignal::new(false);
    let load_pm2 = move || {
        pm2_loading.set(true);
        leptos::task::spawn_local(async move {
            match api::get::<Vec<String>>("/api/pm2-processes").await {
                Ok(v) => pm2.set(v),
                Err(e) => toast_error(e),
            }
            pm2_loading.set(false);
        });
    };
    Effect::new(move |_| {
        if kind.get() == "pm2" {
            load_pm2();
        }
    });
    let pm2_current = move || {
        config.with(|c| {
            c.get(PM2_KEY)
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        })
    };

    // Why the target can't use domain expiry (upstream checkDomain), checked 500 ms after the last edit.
    let domain_probe = Memo::new(move |_| {
        let grpc = config.with(|c| c.get("grpcUrl").cloned());
        form.with(|m| {
            m.as_ref()
                .filter(|m| DOMAIN_EXPIRY_TYPES.contains(&m.kind.as_str()))
                .map(|m| (m.kind.clone(), m.url.clone(), m.hostname.clone(), grpc))
        })
    });
    let domain_reason = RwSignal::new(None::<String>);
    let domain_check_gen = StoredValue::new(0u32);
    Effect::new(move |_| {
        let probe = domain_probe.get();
        // Drop the previous target's warning; a new one appears only once this probe answers.
        domain_reason.set(None);
        domain_check_gen.update_value(|g| *g = g.wrapping_add(1));
        let generation = domain_check_gen.get_value();
        let Some((kind, url, hostname, grpc)) = probe else {
            domain_reason.set(None);
            return;
        };
        let mut m = Monitor {
            kind,
            url,
            hostname,
            ..Default::default()
        };
        if let Some(g) = grpc {
            m.config.insert("grpcUrl".into(), g);
        }
        leptos::task::spawn_local(async move {
            gloo_timers::future::TimeoutFuture::new(500).await;
            if domain_check_gen.try_get_value() != Some(generation) {
                return;
            }
            if let Ok(res) = api::post::<_, Value>("/api/check-domain", &m).await
                && domain_check_gen.try_get_value() == Some(generation)
            {
                domain_reason.try_set(domain_check_reason(&res));
            }
        });
    });
    let domain_expiry_on =
        move || config.with(|c| c.get(DOMAIN_EXPIRY_KEY).and_then(Value::as_bool) == Some(true));

    let set_kind = move |new_kind: String| {
        let new_info = s.type_info(&new_kind);
        form.update(|m| {
            if let Some(m) = m {
                let old_info = s.type_info(&m.kind);
                m.config = config.get_untracked();
                m.kind = new_kind;
                on_type_change(m, old_info.as_ref(), new_info.as_ref(), true);
                config.set(m.config.clone());
                conditions.set(m.conditions.clone());
            }
        });
    };

    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let navigate = navigate.clone();
        let Some(mut m) = form.get_untracked() else {
            return;
        };
        m.config = config.get_untracked();
        m.tags = tags.get_untracked();
        m.conditions = conditions.get_untracked();
        m.accepted_statuscodes = parse_codes(&codes_text.get_untracked());
        m.name = m.name.trim().to_string();
        if let Some(info) = info.get_untracked() {
            if let Err(e) = validate(&info.fields, &m.config) {
                toast_error(e);
                return;
            }
            if !info.supports_conditions {
                m.conditions = Value::Array(vec![]);
            }
        }
        leptos::task::spawn_local(async move {
            let orig = original_intervals.get_value();
            let low = (m.interval < 20 || m.retry_interval < 20)
                && (m.interval, m.retry_interval) != orig;
            if low
                && !confirm_with(crate::components::confirm::ConfirmOpts {
                    message: t("lowIntervalWarning"),
                    ..Default::default()
                })
                .await
            {
                return;
            }
            processing.set(true);
            let res = match mode {
                Mode::Edit(id) => api::put::<_, Monitor>(&format!("/api/monitors/{id}"), &m).await,
                _ => api::post::<_, Monitor>("/api/monitors", &m).await,
            };
            processing.set(false);
            match res {
                Ok(saved) => {
                    let id = saved.id;
                    s.monitors.update(|ms| {
                        ms.insert(id, saved.clone());
                    });
                    if matches!(mode, Mode::Edit(_)) {
                        toast_success(t("Saved."));
                        load(saved);
                    } else {
                        toast_success(t("successAdded"));
                        navigate(&format!("/dashboard/{id}"), NavigateOptions::default());
                    }
                }
                Err(e) => toast_error(e),
            }
        });
    };

    // ----- small binding helpers -----
    let text = move |id: &'static str,
                     label: &'static str,
                     get: fn(&Monitor) -> String,
                     set: fn(&mut Monitor, String),
                     ty: &'static str,
                     required: bool| {
        view! {
            <div class="mb-3">
                <label class="form-label" for=id>{t(label)}</label>
                <input id=id type=ty class="form-control" required=required
                    prop:value=move || form.with(|m| m.as_ref().map(get).unwrap_or_default())
                    on:input=move |e| { let v = event_target_value(&e); form.update(|m| if let Some(m) = m { set(m, v) }); }/>
            </div>
        }
    };
    let number = move |id: &'static str,
                       label: String,
                       get: fn(&Monitor) -> f64,
                       set: fn(&mut Monitor, f64),
                       min: f64,
                       step: &'static str| {
        view! {
            <div class="mb-3">
                <label class="form-label" for=id>{label}</label>
                <input id=id type="number" class="form-control" min=min step=step required
                    prop:value=move || form.with(|m| m.as_ref().map(get).map(|v| v.to_string()).unwrap_or_default())
                    on:change=move |e| {
                        if let Ok(v) = event_target_value(&e).parse::<f64>() {
                            form.update(|m| if let Some(m) = m { set(m, v.max(min)) });
                        }
                    }/>
            </div>
        }
    };
    let check = move |id: &'static str,
                      label: &'static str,
                      get: fn(&Monitor) -> bool,
                      set: fn(&mut Monitor, bool),
                      help: Option<&'static str>| {
        view! {
            <div class="mb-3 form-check">
                <input id=id type="checkbox" class="form-check-input"
                    prop:checked=move || form.with(|m| m.as_ref().is_some_and(get))
                    on:change=move |e| { let v = event_target_checked(&e); form.update(|m| if let Some(m) = m { set(m, v) }); }/>
                <label class="form-check-label" for=id>{t(label)}</label>
                {help.map(|h| view! { <div class="form-text">{t(h)}</div> })}
            </div>
        }
    };
    let id_select = move |id: &'static str,
                          label: &'static str,
                          options: Signal<Vec<(i64, String)>>,
                          get: fn(&Monitor) -> Option<i64>,
                          set: fn(&mut Monitor, Option<i64>),
                          none_label: &'static str| {
        view! {
            <div class="mb-3">
                <label class="form-label" for=id>{t(label)}</label>
                <select id=id class="form-select"
                    prop:value=move || form.with(|m| m.as_ref().and_then(get).map(|v| v.to_string()).unwrap_or_default())
                    on:change=move |e| { let v = event_target_value(&e).parse::<i64>().ok(); form.update(|m| if let Some(m) = m { set(m, v) }); }>
                    <option value="" prop:selected=move || form.with(|m| m.as_ref().and_then(get).is_none())>{t(none_label)}</option>
                    {move || options.get().into_iter().map(|(v, l)| view! {
                        <option value=v.to_string() prop:selected=move || form.with(|m| m.as_ref().and_then(get) == Some(v))>{l}</option>
                    }).collect::<Vec<_>>()}
                </select>
            </div>
        }
    };

    let title = move || match mode {
        Mode::Edit(_) => t("Edit"),
        _ => t("Add New Monitor"),
    };
    let group_options = Signal::derive(move || {
        let self_id = form.with(|m| m.as_ref().map(|m| m.id)).unwrap_or(0);
        s.monitors.with(|ms| {
            // Exclude self and descendants so a group can't become its own ancestor.
            let is_descendant = |mut id: i64| {
                let mut hops = 0;
                while let Some(p) = ms.get(&id).and_then(|m| m.parent_id) {
                    if p == self_id || hops > 64 {
                        return true;
                    }
                    id = p;
                    hops += 1;
                }
                false
            };
            ms.values()
                .filter(|m| {
                    m.kind == "group" && (self_id == 0 || (m.id != self_id && !is_descendant(m.id)))
                })
                .map(|m| (m.id, m.name.clone()))
                .collect::<Vec<_>>()
        })
    });
    let push_url = move || {
        form.with(|m| m.as_ref().and_then(|m| m.push_token.clone()))
            .map(|tok| {
                format!(
                    "{}/api/push/{tok}?status=up&msg=OK&ping=",
                    state::base_url()
                )
            })
            .unwrap_or_default()
    };
    let copy_push = move |_| state::copy_text(&push_url());

    view! {
        <div class="monitor-edit">
            <h1 class="mb-3">{title}</h1>
            <Show when=move || form.with(Option::is_some) fallback=|| view! { <div class="shadow-box">"…"</div> }>
                <form class="shadow-box edit-form" on:submit=submit.clone()>
                    <div class="edit-cols">
                        <div class="edit-col">
                            <h2 class="mb-2">{move || t("General")}</h2>
                            <div class="mb-3">
                                <label class="form-label" for="type">{move || t("Monitor Type")}</label>
                                <select id="type" class="form-select" prop:value=move || kind.get()
                                    on:change=move |e| set_kind(event_target_value(&e))>
                                    {move || group_types(&s.monitor_types.get(), s.server_info.with(|i| i.as_ref().is_some_and(|i| i.is_container))).into_iter().map(|(label, types)| view! {
                                        <optgroup label=t(label)>
                                            {types.into_iter().map(|ti| {
                                                let id = ti.id.clone();
                                                view! { <option value=ti.id.clone() prop:selected=move || kind.get() == id>{t(&ti.name)}</option> }
                                            }).collect::<Vec<_>>()}
                                        </optgroup>
                                    }).collect::<Vec<_>>()}
                                </select>
                            </div>
                            {text("name", "Friendly Name", |m| m.name.clone(), |m, v| m.name = v, "text", true)}
                            <Show when=move || has("url")>
                                {text("url", "URL", |m| m.url.clone().unwrap_or_default(), |m, v| m.url = Some(v).filter(|v| !v.is_empty()), "url", true)}
                            </Show>
                            <Show when=move || has("hostname")>
                                {text("hostname", "Hostname", |m| m.hostname.clone().unwrap_or_default(), |m, v| m.hostname = Some(v.trim().to_string()).filter(|v| !v.is_empty()), "text", true)}
                            </Show>
                            <Show when=move || has("port")>
                                <div class="mb-3">
                                    <label class="form-label" for="port">{move || t("Port")}</label>
                                    <input id="port" type="number" class="form-control" min="0" max="65535"
                                        prop:value=move || form.with(|m| m.as_ref().and_then(|m| m.port).map(|p| p.to_string()).unwrap_or_default())
                                        on:change=move |e| { let v = event_target_value(&e).parse::<i32>().ok(); form.update(|m| if let Some(m) = m { m.port = v }); }/>
                                </div>
                            </Show>
                            <Show when=move || kind.get() == "push">
                                <div class="mb-3">
                                    <label class="form-label" for="push-url">{move || t("PushUrl")}</label>
                                    <div class="input-group">
                                        <input id="push-url" class="form-control" readonly prop:value=push_url/>
                                        <button type="button" class="btn btn-outline" title=move || t("Copy to Clipboard") on:click=copy_push><Icon name="copy"/></button>
                                    </div>
                                    <div class="form-text">
                                        {move || tf("needPushEvery", &[&form.with(|m| m.as_ref().map(|m| m.interval).unwrap_or(60)).to_string()])}
                                        <br/>
                                        {move || tf("pushOptionalParams", &["status, msg, ping"])}
                                    </div>
                                    <pre class="code mt-2">{move || format!("curl \"{}\"", push_url())}</pre>
                                    <button type="button" class="btn btn-primary"
                                        on:click=move |_| form.update(|m| if let Some(m) = m { m.push_token = new_push_token() })>
                                        {move || t("Reset Token")}
                                    </button>
                                </div>
                            </Show>
                            <Show when=move || has("docker_host")>
                                {id_select("docker-host", "Docker Host",
                                    Signal::derive(move || docker_hosts.get().into_iter().map(|d| (d.id, d.name)).collect()),
                                    |m| m.docker_host_id, |m, v| m.docker_host_id = v, "None")}
                                <button type="button" class="btn btn-sm btn-outline mb-3" on:click=move |_| show_docker.set(true)>{move || t("Setup Docker Host")}</button>
                            </Show>
                            <Show when=move || has("remote_browser")>
                                {id_select("remote-browser", "Remote Browser",
                                    Signal::derive(move || browsers.get().into_iter().map(|b| (b.id, b.name)).collect()),
                                    |m| m.remote_browser_id, |m, v| m.remote_browser_id = v, "None")}
                                <button type="button" class="btn btn-sm btn-outline mb-3" on:click=move |_| show_browsers.set(true)>{move || t("Add a Remote Browser")}</button>
                            </Show>
                            <Show when=move || kind.get() == "pm2">
                                <div class="mb-3">
                                    <label class="form-label" for="pm2-process">{move || t("Select PM2 process")}</label>
                                    <div class="input-group">
                                        <select id="pm2-process" class="form-select"
                                            on:change=move |e| {
                                                let v = event_target_value(&e);
                                                if !v.is_empty() {
                                                    config.update(|c| { c.insert(PM2_KEY.into(), Value::String(v)); });
                                                }
                                            }>
                                            <option value="" selected=move || !pm2.with(|l| l.contains(&pm2_current()))>{move || t("Select PM2 process")}</option>
                                            {move || pm2.get().into_iter().map(|name| {
                                                let n = name.clone();
                                                view! { <option value=name.clone() selected=move || pm2_current() == n>{name.clone()}</option> }
                                            }).collect::<Vec<_>>()}
                                        </select>
                                        <button type="button" class="btn btn-outline" disabled=move || pm2_loading.get() on:click=move |_| load_pm2()>
                                            {move || if pm2_loading.get() { t("Loading...") } else { t("Refresh") }}
                                        </button>
                                    </div>
                                </div>
                            </Show>

                            <FieldForm fields=fields value=config/>

                            {move || number("interval", tf("checkEverySecond", &[&form.with(|m| m.as_ref().map(|m| m.interval).unwrap_or(60)).to_string()]),
                                |m| f64::from(m.interval), |m, v| m.interval = v as i32, 1.0, "1")}
                            {number("retries", t("Retries"), |m| f64::from(m.max_retries), |m, v| m.max_retries = v as i32, 0.0, "1")}
                            {move || number("retry-interval", tf("retryCheckEverySecond", &[&form.with(|m| m.as_ref().map(|m| m.retry_interval).unwrap_or(60)).to_string()]),
                                |m| f64::from(m.retry_interval), |m, v| m.retry_interval = v as i32, 1.0, "1")}
                            {move || {
                                let r = form.with(|m| m.as_ref().map(|m| m.resend_interval).unwrap_or(0));
                                let label = if r > 0 { tf("resendEveryXTimes", &[&r.to_string()]) } else { t("resendDisabled") };
                                number("resend", format!("{} ({label})", t("Resend Notification if Down X times consecutively")),
                                    |m| f64::from(m.resend_interval), |m, v| m.resend_interval = v as i32, 0.0, "1")
                            }}
                            <div class="mb-3 form-check">
                                <input id="notify-pending" type="checkbox" class="form-check-input"
                                    prop:checked=move || config.with(|c| c.get("notifyPending").and_then(Value::as_bool) == Some(true))
                                    on:change=move |e| {
                                        let v = event_target_checked(&e);
                                        config.update(|c| { c.insert("notifyPending".into(), Value::Bool(v)); });
                                    }/>
                                <label class="form-check-label" for="notify-pending">{move || t("notifyPendingLabel")}</label>
                                <div class="form-text">{move || t("notifyPendingHelp")}</div>
                            </div>
                            <div class="my-3">
                                <label for="slow-response" class="form-label">{move || t("slowResponseLabel")}</label>
                                <input id="slow-response" type="number" class="form-control" min="0" step="1"
                                    prop:value=move || config.with(|c| c.get("slowResponseMs").and_then(Value::as_f64).map(|v| v.to_string()).unwrap_or_default())
                                    on:change=move |e| {
                                        let v = event_target_value(&e).parse::<f64>().ok().filter(|v| *v > 0.0);
                                        config.update(|c| match v {
                                            Some(v) => { c.insert("slowResponseMs".into(), Value::from(v)); }
                                            None => { c.remove("slowResponseMs"); }
                                        });
                                    }/>
                                <div class="form-text">{move || t("slowResponseHelp")}</div>
                            </div>
                            <Show when=move || !matches!(kind.get().as_str(), "push" | "group" | "manual")>
                                {number("timeout", t("Request Timeout"), |m| m.timeout, |m, v| m.timeout = v, 0.0, "0.1")}
                            </Show>

                            <h2 class="mt-4 mb-2">{move || t("Advanced")}</h2>
                            // SMTP reports the certificate of SMTPS / STARTTLS sessions.
                            <Show when=move || tls().1 || kind.get() == "smtp">
                                {check("expiry-notification", "Certificate Expiry Notification", |m| m.expiry_notification, |m, v| m.expiry_notification = v, None)}
                            </Show>
                            <Show when=move || tls().0>
                                {check("ignore-tls", "ignoreTLSError", |m| m.ignore_tls, |m, v| m.ignore_tls = v, None)}
                            </Show>
                            <Show when=move || DOMAIN_EXPIRY_TYPES.contains(&kind.get().as_str())>
                                <div class="mb-3 form-check">
                                    <input id="domain-expiry-notification" type="checkbox" class="form-check-input"
                                        prop:checked=domain_expiry_on
                                        on:change=move |e| {
                                            let v = event_target_checked(&e);
                                            config.update(|c| { c.insert(DOMAIN_EXPIRY_KEY.into(), Value::Bool(v)); });
                                        }/>
                                    <label class="form-check-label" for="domain-expiry-notification">{move || t("labelDomainNameExpiryNotification")}</label>
                                    <div class="form-text">{move || t("domainExpiryNotificationHelp")}</div>
                                    {move || domain_reason.get().filter(|_| domain_expiry_on()).map(|r| view! { <div class="form-text">{r}</div> })}
                                </div>
                            </Show>
                            {check("upside-down", "Upside Down Mode", |m| m.upside_down, |m, v| m.upside_down = v, Some("upsideDownModeDescription"))}
                            <Show when=move || tls().1>
                                <div class="mb-3">
                                    <label class="form-label" for="codes">{move || t("Accepted Status Codes")}</label>
                                    <input id="codes" class="form-control" placeholder="200-299" prop:value=move || codes_text.get()
                                        on:input=move |e| codes_text.set(event_target_value(&e))/>
                                    <div class="form-text">{move || t("acceptedStatusCodesDescription")}" (100-199, 200-299, 300-399, 400-499, 500-599, 404, ...)"</div>
                                </div>
                            </Show>
                            <div class="mb-3">
                                <label class="form-label" for="description">{move || t("Description")}</label>
                                <textarea id="description" class="form-control" rows="2"
                                    prop:value=move || form.with(|m| m.as_ref().and_then(|m| m.description.clone()).unwrap_or_default())
                                    on:input=move |e| { let v = event_target_value(&e); form.update(|m| if let Some(m) = m { m.description = Some(v).filter(|v| !v.is_empty()) }); }></textarea>
                            </div>
                            {id_select("parent", "Monitor Group", group_options, |m| m.parent_id, |m, v| m.parent_id = v, "None")}
                            <button type="button" class="btn btn-sm btn-outline mb-3" on:click=move |_| show_group.set(true)>{move || t("New Group")}</button>
                            <div class="mb-3">
                                <label class="form-label">{move || t("Tags")}</label>
                                <TagPicker value=tags/>
                            </div>
                            <Show when=move || info.with(|i| i.as_ref().is_some_and(|i| i.supports_conditions))>
                                <h2 class="mt-4 mb-2">{move || t("Conditions")}</h2>
                                <ConditionsEditor value=conditions
                                    variables=Signal::derive(move || info.with(|i| i.as_ref().map(|i| i.condition_variables.clone()).unwrap_or_default()))/>
                            </Show>
                        </div>

                        <div class="edit-col">
                            <h2 class="mb-2">{move || t("Notifications")}</h2>
                            <Show when=move || s.notifications.with(Vec::is_empty)>
                                <p>{move || t("Not available, please setup.")}</p>
                            </Show>
                            {move || s.notifications.get().into_iter().map(|n| {
                                let nid = n.id;
                                let id = format!("notification-{nid}");
                                view! {
                                    <div class="mb-2 form-check">
                                        <input id=id.clone() type="checkbox" class="form-check-input"
                                            prop:checked=move || form.with(|m| m.as_ref().is_some_and(|m| m.notification_ids.contains(&nid)))
                                            on:change=move |e| {
                                                let on = event_target_checked(&e);
                                                form.update(|m| if let Some(m) = m {
                                                    m.notification_ids.retain(|x| *x != nid);
                                                    if on { m.notification_ids.push(nid); } else { m.notification_delays.remove(&nid); }
                                                });
                                            }/>
                                        <label class="form-check-label" for=id>
                                            {n.name.clone()}
                                            {n.is_default.then(|| view! { <span class="badge bg-primary ms-2">{t("Default")}</span> })}
                                        </label>
                                        <a href="#" class="ms-2" on:click=move |e| {
                                            e.prevent_default();
                                            editing_notification.set(s.notifications.with_untracked(|l| l.iter().find(|x| x.id == nid).cloned()));
                                            show_notification.set(true);
                                        }>{t("Edit")}</a>
                                        // Escalation: alert this channel only when the monitor is still down after N minutes.
                                        <Show when=move || form.with(|m| m.as_ref().is_some_and(|m| m.notification_ids.contains(&nid)))>
                                            <div class="d-flex gap-2 align-items-center ms-4 mt-1">
                                                <label class="form-text m-0" for=format!("notification-delay-{nid}")>{t("Alert after (minutes down)")}</label>
                                                <input id=format!("notification-delay-{nid}") type="number" min="0" max="10080" step="1"
                                                    class="form-control form-control-sm" style="max-width: 6rem"
                                                    prop:value=move || form.with(|m| m.as_ref().and_then(|m| m.notification_delays.get(&nid).copied()).unwrap_or(0).to_string())
                                                    on:change=move |e| {
                                                        let v = event_target_value(&e).parse::<i32>().unwrap_or(0).clamp(0, 10080);
                                                        form.update(|m| if let Some(m) = m {
                                                            if v == 0 { m.notification_delays.remove(&nid); } else { m.notification_delays.insert(nid, v); }
                                                        });
                                                    }/>
                                            </div>
                                        </Show>
                                    </div>
                                }
                            }).collect::<Vec<_>>()}
                            <button type="button" class="btn btn-sm btn-outline mb-3"
                                on:click=move |_| { editing_notification.set(None); show_notification.set(true); }>
                                {move || t("Setup Notification")}
                            </button>

                            <Show when=move || has("url") || tls().1>
                                <h2 class="mt-4 mb-2">{move || t("Proxy")}</h2>
                                {id_select("proxy", "Proxy",
                                    Signal::derive(move || proxies.with(|l| l.iter().map(|p| (p.id, proxy_label(p))).collect())),
                                    |m| m.proxy_id, |m, v| m.proxy_id = v, "No Proxy")}
                                <button type="button" class="btn btn-sm btn-outline mb-3" on:click=move |_| show_proxies.set(true)>{move || t("Setup Proxy")}</button>
                            </Show>
                        </div>
                    </div>
                    <div class="fixed-bottom-bar">
                        <button class="btn btn-primary" type="submit" disabled=move || processing.get()>{move || t("Save")}</button>
                    </div>
                </form>
            </Show>

            <NotificationDialog show=show_notification editing=editing_notification
                on_saved=move |n: Notification| {
                    // A new notification is switched on for this monitor, as upstream does.
                    form.update(|m| if let Some(m) = m && !m.notification_ids.contains(&n.id) {
                        m.notification_ids.push(n.id);
                    });
                }/>
            <Modal show=show_proxies title=Signal::derive(|| t("Setup Proxy"))><ProxiesSettings/></Modal>
            <Modal show=show_docker title=Signal::derive(|| t("Setup Docker Host"))><DockerSettings/></Modal>
            <Modal show=show_browsers title=Signal::derive(|| t("Add a Remote Browser"))><RemoteBrowsersSettings/></Modal>
            <Modal show=show_group title=Signal::derive(|| t("New Group"))>
                <div class="mb-3">
                    <label class="form-label" for="new-group-name">{move || t("Group Name")}</label>
                    <input id="new-group-name" class="form-control" autofocus prop:value=move || group_name.get()
                        on:input=move |e| group_name.set(event_target_value(&e))
                        on:keydown=move |e| if e.key() == "Enter" { e.prevent_default(); create_group() }/>
                </div>
                <div class="btn-row justify-end">
                    <button type="button" class="btn btn-secondary" on:click=move |_| show_group.set(false)>{move || t("Cancel")}</button>
                    <button type="button" class="btn btn-primary" disabled=move || group_name.with(|n| n.trim().is_empty())
                        on:click=move |_| create_group()>{move || t("Confirm")}</button>
                </div>
            </Modal>
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(id: &str) -> MonitorTypeInfo {
        MonitorTypeInfo {
            id: id.into(),
            name: id.into(),
            common: vec![],
            fields: vec![],
            supports_conditions: false,
            condition_variables: vec![],
        }
    }

    #[test]
    fn grouping_keeps_unknown_types() {
        let g = group_types(
            &[
                info("postgres"),
                info("http"),
                info("brand-new"),
                info("tailscale-ping"),
            ],
            true,
        );
        let labels: Vec<&str> = g.iter().map(|(l, _)| *l).collect();
        assert_eq!(
            labels,
            vec!["General Monitor Type", "monitorTypeDatabase", "Other"]
        );
        assert_eq!(g[2].1[0].id, "brand-new");
    }

    #[test]
    fn type_defaults() {
        let mut m = Monitor {
            kind: "dns".into(),
            ..Default::default()
        };
        on_type_change(&mut m, None, None, true);
        assert_eq!(m.port, Some(53));
        m.kind = "ping".into();
        on_type_change(&mut m, None, None, true);
        assert_eq!((m.port, m.timeout), (None, 10.0));
        m.port = Some(8080);
        m.kind = "dns".into();
        on_type_change(&mut m, None, None, false);
        assert_eq!(m.port, Some(8080));

        // http <-> websocket-upgrade swaps untouched defaults only.
        let mut m = Monitor {
            kind: "websocket-upgrade".into(),
            url: Some("https://".into()),
            ..Default::default()
        };
        on_type_change(&mut m, None, None, true);
        assert_eq!(
            (m.url.as_deref(), m.accepted_statuscodes.clone()),
            (Some("wss://"), vec!["1000".to_string()])
        );
        m.kind = "http".into();
        on_type_change(&mut m, None, None, true);
        assert_eq!(
            (m.url.as_deref(), m.accepted_statuscodes.clone()),
            (Some("https://"), vec!["200-299".to_string()])
        );
        m.url = Some("https://x".into());
        m.kind = "websocket-upgrade".into();
        on_type_change(&mut m, None, None, true);
        assert_eq!(m.url.as_deref(), Some("https://x"));

        // A config value equal to the old type's default is replaced by the new type's default.
        let mut a = info("mysql");
        a.fields = vec![
            ruptime_core::Field::text("databaseConnectionString", "c").default_value("mysql://"),
        ];
        let mut b = info("postgres");
        b.fields = vec![
            ruptime_core::Field::text("databaseConnectionString", "c").default_value("postgres://"),
        ];
        let mut m = Monitor {
            kind: "postgres".into(),
            ..Default::default()
        };
        m.config
            .insert("databaseConnectionString".into(), "mysql://".into());
        m.conditions = serde_json::json!([{"type": "expression"}]);
        on_type_change(&mut m, Some(&a), Some(&b), true);
        assert_eq!(
            m.config.get("databaseConnectionString"),
            Some(&Value::from("postgres://"))
        );
        assert_eq!(m.conditions, Value::Array(vec![]));
    }

    #[test]
    fn http_options_per_type() {
        // (ignore TLS, cert expiry + status codes)
        assert_eq!(http_options("http", true, ""), (true, true));
        assert_eq!(http_options("real-browser", true, ""), (false, false));
        assert_eq!(http_options("redis", false, ""), (true, false));
        assert_eq!(http_options("globalping", false, "http"), (true, true));
        assert_eq!(http_options("globalping", false, "ping"), (false, false));
        for kind in ["smtp", "grpc-keyword", "port", "mqtt", "ping"] {
            assert_eq!(http_options(kind, false, ""), (false, false));
        }
    }

    #[test]
    fn inactive_proxy_is_marked() {
        let mut p = Proxy {
            protocol: "http".into(),
            host: "proxy".into(),
            port: 3128,
            ..Default::default()
        };
        assert_eq!(proxy_label(&p), "http://proxy:3128");
        p.active = false;
        assert_eq!(proxy_label(&p), "http://proxy:3128 (disabled)");
    }

    #[test]
    fn codes() {
        assert_eq!(parse_codes("200-299, 404"), vec!["200-299", "404"]);
        assert!(parse_codes(" ").is_empty());
    }

    #[test]
    fn domain_reason_fills_named_placeholders() {
        let res = serde_json::json!({"ok": false, "msg": "{domain} / .{publicSuffix}", "msgi18n": true,
            "meta": {"domain": "example.local", "publicSuffix": "local"}});
        assert_eq!(
            domain_check_reason(&res).as_deref(),
            Some("example.local / .local")
        );
        assert_eq!(domain_check_reason(&serde_json::json!({"ok": true})), None);
    }
}
