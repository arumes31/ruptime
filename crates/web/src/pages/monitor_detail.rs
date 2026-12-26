//! Monitor details (upstream pages/Details.vue). OWNER: web-core agent.
use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::components::A;
use leptos_router::hooks::{use_navigate, use_params_map};
use ruptime_core::{CertInfo, Heartbeat, Monitor, Page, UptimeSummary};
use serde_json::Value;

use super::dashboard::DashboardShell;
use crate::components::admin::common::PlainText;
use crate::components::badge_dialog::BadgeDialog;
use crate::components::confirm::confirm;
use crate::components::events_table::{EventsTable, PER_PAGE, Pager};
use crate::components::format::{fmt_datetime, fmt_ping};
use crate::components::heartbeat_bar::HeartbeatBar;
use crate::components::icons::Icon;
use crate::components::modal::Modal;
use crate::components::monitor_list::confirm_delete;
use crate::components::ping_chart::PingChart;
use crate::components::status_badge::status_class;
use crate::components::tags::TagBadge;
use crate::components::toast::{toast_error, toast_success};
use crate::components::uptime::format_uptime;
use crate::i18n::{t, tf, tn};
use crate::{api, state};

/// Hide the password part of `scheme://user:pass@host` (upstream filterPassword).
pub fn filter_password(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return url.to_string();
    };
    // Userinfo ends at the last '@' of the authority, so a password holding '@' is masked whole.
    let (authority, tail) = rest.split_at(rest.find(['/', '?', '#']).unwrap_or(rest.len()));
    let Some((auth, host)) = authority.rsplit_once('@') else {
        return url.to_string();
    };
    match auth.split_once(':') {
        Some((user, _)) => format!("{scheme}://{user}:****@{host}{tail}"),
        None => url.to_string(),
    }
}

/// A database connection string without its secrets. URLs: everything between the user name and the last '@'
/// is masked (a password may hold '/', '?' or '@') and the query is dropped; `key=value;...` strings: every
/// password-like value is masked.
pub fn safe_conn(s: &str) -> String {
    let no_query = |s: &str| s.split(['?', '#']).next().unwrap_or_default().to_string();
    if let Some((scheme, rest)) = s.split_once("://") {
        return match rest
            .rsplit_once('@')
            .and_then(|(auth, host)| Some((auth.split_once(':')?.0, host)))
        {
            Some((user, host)) => format!("{scheme}://{user}:****@{}", no_query(host)),
            None => format!("{scheme}://{}", no_query(rest)),
        };
    }
    s.split(';')
        .map(|part| match part.split_once('=') {
            Some((k, _))
                if ["pass", "pwd", "secret", "token", "key"]
                    .iter()
                    .any(|w| k.to_lowercase().contains(w)) =>
            {
                format!("{k}=****")
            }
            _ => part.to_string(),
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// What a monitor checks, for the header (upstream Details.vue, the block under the title).
#[derive(Debug, Default, PartialEq)]
pub struct Target {
    pub text: String,
    /// `text` is a link to this URL.
    pub href: Option<String>,
    /// (label key, value) rows below it.
    pub extra: Vec<(&'static str, String)>,
}

/// Target description per monitor type. Push monitors are handled by the page (push URL with copy button).
pub fn target(m: &Monitor) -> Target {
    let cfg = |k: &str| {
        m.config
            .get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_string()
    };
    let host = m.hostname.clone().unwrap_or_default();
    let host_port = match m.port {
        Some(p) => format!("{host}:{p}"),
        None => host.clone(),
    };
    let link = |url: &Option<String>| Target {
        text: url.as_deref().map(filter_password).unwrap_or_default(),
        href: url.clone().filter(|u| !u.is_empty()),
        extra: vec![],
    };
    let plain = |text: String| Target {
        text,
        ..Default::default()
    };
    let keyword = || {
        let inverted = m.config.get("invertKeyword").and_then(Value::as_bool) == Some(true);
        (
            "Keyword",
            format!("{}{}", cfg("keyword"), if inverted { " ↧" } else { "" }),
        )
    };
    match m.kind.as_str() {
        "http" | "real-browser" | "websocket-upgrade" => link(&m.url),
        "keyword" => Target {
            extra: vec![keyword()],
            ..link(&m.url)
        },
        "json-query" => Target {
            extra: vec![
                ("Json Query", cfg("jsonPath")),
                ("Expected Value", cfg("expectedValue")),
            ],
            ..link(&m.url)
        },
        "port" => plain(format!("{} {host_port}", t("TCP Port"))),
        "ping" => plain(format!("{}: {host}", t("Ping"))),
        "globalping" => {
            // The target lives in the config (older monitors: in the common columns).
            let or =
                |a: String, b: &Option<String>| Some(a).filter(|a| !a.is_empty()).or(b.clone());
            let mut tg = if cfg("subtype") == "http" {
                link(&or(cfg("url"), &m.url))
            } else {
                let port = m.config.get("port").and_then(Value::as_i64);
                let host = or(cfg("hostname"), &m.hostname).unwrap_or_default();
                plain(match port.or(m.port.map(i64::from)) {
                    Some(p) => format!("{host}:{p}"),
                    None => host,
                })
            };
            tg.extra.push(("Location", cfg("location")));
            if cfg("subtype") == "dns" {
                tg.extra
                    .push(("Resource Record Type", cfg("dns_resolve_type")));
            }
            tg
        }
        "dns" => Target {
            text: format!("[{}] {host}", cfg("dns_resolve_type")),
            extra: vec![("Resolver Server", cfg("dns_resolve_server"))],
            ..Default::default()
        },
        "docker" => plain(format!(
            "{}: {}",
            t("Docker Container"),
            cfg("docker_container")
        )),
        "gamedig" => plain(format!("Gamedig - {}: {host_port}", cfg("game"))),
        "grpc-keyword" => Target {
            text: format!("gRPC - {}", filter_password(&cfg("grpcUrl"))),
            extra: vec![keyword()],
            ..Default::default()
        },
        "mongodb" | "mysql" | "postgres" | "redis" => {
            plain(safe_conn(&cfg("databaseConnectionString")))
        }
        "oracledb" => plain(t("oracledbConnectionString").replace(
            "{connectionString}",
            &safe_conn(&cfg("databaseConnectionString")),
        )),
        "sqlserver" => plain(format!(
            "SQL Server: {}",
            safe_conn(&cfg("databaseConnectionString"))
        )),
        "mqtt" => plain(format!("MQTT: {host_port}/{}", cfg("mqttTopic"))),
        "radius" => plain(format!("Radius: {}", filter_password(&host))),
        "steam" => plain(format!("{}: {host_port}", t("Steam Game Server"))),
        "push" | "group" | "manual" => Target::default(),
        _ => plain(host_port),
    }
}

/// Human-readable seconds, e.g. 90 -> "1m 30s" (upstream secondsToHumanReadableFormat).
pub fn human_secs(secs: i32) -> String {
    let (d, h, m, s) = (
        secs / 86400,
        secs % 86400 / 3600,
        secs % 3600 / 60,
        secs % 60,
    );
    let parts: Vec<String> = [(d, "d"), (h, "h"), (m, "m"), (s, "s")]
        .iter()
        .filter(|(v, _)| *v > 0)
        .map(|(v, u)| format!("{v}{u}"))
        .collect();
    if parts.is_empty() {
        "0s".into()
    } else {
        parts.join(" ")
    }
}

#[component]
pub fn MonitorDetail() -> impl IntoView {
    let params = use_params_map();
    let id = Memo::new(move |_| {
        params
            .with(|p| p.get("id").and_then(|v| v.parse::<i64>().ok()))
            .unwrap_or(0)
    });
    view! {
        <DashboardShell>
            {move || { let id = id.get(); view! { <Details id=id/> } }}
        </DashboardShell>
    }
}

/// `GET /api/monitors/{id}/domain-info`.
#[derive(Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct DomainInfo {
    expires_on: chrono::DateTime<chrono::Utc>,
    days_remaining: i64,
}

/// Common name of a certificate subject ("CN=a, O=b" -> "a"), else the whole subject.
pub fn common_name(subject: &str) -> &str {
    subject
        .split(',')
        .find_map(|p| p.trim().strip_prefix("CN="))
        .unwrap_or(subject)
}

/// The chain from the leaf to the root, each with its days left.
fn cert_path(chain: Vec<CertInfo>) -> impl IntoView {
    view! {
        <ol class="cert-path">
            {chain.into_iter().map(|c| {
                let days = c.days_remaining;
                let class = match days {
                    Some(d) if d <= 7 => "bg-danger",
                    Some(d) if d <= 30 => "bg-warning",
                    _ => "bg-primary",
                };
                let name = c.subject.as_deref().map(common_name).unwrap_or("?").to_string();
                view! {
                    <li>
                        <span class="cert-name">{name}</span>
                        <small class="text-muted">{t(&c.cert_type)}</small>
                        {days.map(|d| view! { <span class=format!("badge rounded-pill {class}")>{tn("days", d)}</span> })}
                    </li>
                }
            }).collect::<Vec<_>>()}
        </ol>
    }
}

/// One certificate of the chain (upstream CertificateInfoRow.vue).
fn cert_row(c: CertInfo) -> impl IntoView {
    let date =
        |d: Option<chrono::DateTime<chrono::Utc>>| d.map(|d| fmt_datetime(&d)).unwrap_or_default();
    let rows = [
        ("Subject:", c.subject.clone().unwrap_or_default()),
        ("Valid From:", date(c.valid_from)),
        ("Valid To:", date(c.valid_to)),
        (
            "Days Remaining:",
            c.days_remaining.map(|d| d.to_string()).unwrap_or_default(),
        ),
        ("Issuer:", c.issuer.clone().unwrap_or_default()),
        ("Fingerprint:", c.fingerprint256.clone().unwrap_or_default()),
        ("Certificate Type:", c.cert_type.clone()),
        ("Subject Alternative Names:", c.subject_alt_names.join(", ")),
    ];
    view! {
        <table class="cert-table">
            <tbody>
                {rows.into_iter().filter(|(_, v)| !v.is_empty()).map(|(k, v)| view! {
                    <tr><th scope="row">{t(k)}</th><td>{v}</td></tr>
                }).collect::<Vec<_>>()}
            </tbody>
        </table>
    }
}

#[component]
fn Details(id: i64) -> impl IntoView {
    let s = state::app();
    let navigate = use_navigate();
    let monitor = Memo::new(move |_| s.monitors.with(|m| m.get(&id).cloned()));
    let beats = Signal::derive(move || {
        s.heartbeats
            .with(|h| h.get(&id).cloned().unwrap_or_default())
    });
    let last = Memo::new(move |_| s.last_beat(id));
    let uptime = Memo::new(move |_| s.uptime.with(|u| u.get(&id).cloned()));
    // The start snapshot has only the list's beats; load this monitor's full bar, keeping live beats
    // that arrived meanwhile.
    // A bar that disappears meanwhile was cleared: the answer is stale then.
    let had = s.heartbeats.with_untracked(|h| h.contains_key(&id));
    leptos::task::spawn_local(async move {
        let url = format!("/api/monitors/{id}/heartbeats?limit={}", state::MAX_BEATS);
        if let Ok(mut full) = api::get::<Vec<Heartbeat>>(&url).await {
            full.reverse(); // newest first from the API
            s.heartbeats.update(|h| {
                if had && !h.contains_key(&id) {
                    return;
                }
                let list = h.entry(id).or_default();
                // Saved response bodies stay out of the shared map (the events table loads its own),
                // except those live events already brought.
                let kept: std::collections::HashMap<i64, Option<String>> =
                    list.iter().map(|b| (b.id, b.response.clone())).collect();
                full.iter_mut()
                    .for_each(|b| b.response = kept.get(&b.id).cloned().flatten());
                let newest = full.last().map_or(0, |b| b.id);
                let live: Vec<Heartbeat> = list.drain(..).filter(|b| b.id > newest).collect();
                *list = full;
                for b in live {
                    state::push_beat(list, b);
                }
            });
        }
    });
    // Refresh this monitor's summary when opened (live Uptime events keep it current after that).
    leptos::task::spawn_local(async move {
        if let Ok(u) = api::get::<UptimeSummary>(&format!("/api/monitors/{id}/uptime")).await {
            s.uptime.update(|m| {
                m.insert(id, u);
            });
        }
    });

    // Domain expiry box (upstream Details.vue `domainInfo`), from the cache only.
    let domain_info = LocalResource::new(move || async move {
        api::get::<Option<DomainInfo>>(&format!("/api/monitors/{id}/domain-info"))
            .await
            .ok()
            .flatten()
    });

    let page = RwSignal::new(1usize);
    let events_rev = RwSignal::new(0u32);
    let events = LocalResource::new(move || {
        let p = page.get();
        events_rev.track();
        s.important_live.with(Vec::len); // refetch when a new important beat arrives
        async move {
            api::get::<Page<Heartbeat>>(&format!(
                "/api/monitors/{id}/important-heartbeats?page={p}&per_page={PER_PAGE}"
            ))
            .await
            .unwrap_or_default()
        }
    });

    let header_status = move || match monitor.get() {
        Some(m) if !m.active => ("secondary", t("filterActivePaused")),
        _ => {
            let st = last.get().map(|b| b.status);
            (
                status_class(st),
                crate::components::status_badge::status_text(st),
            )
        }
    };

    let action = move |path: &'static str, ok_msg: &'static str| {
        leptos::task::spawn_local(async move {
            if path == "pause" && !confirm(t("pauseMonitorMsg")).await {
                return;
            }
            match api::post::<_, ()>(&format!("/api/monitors/{id}/{path}"), &()).await {
                Ok(()) => {
                    s.monitors.update(|m| {
                        if let Some(m) = m.get_mut(&id) {
                            m.active = path == "resume";
                        }
                    });
                    toast_success(t(ok_msg));
                }
                Err(e) => toast_error(e),
            }
        });
    };

    let delete = {
        let navigate = navigate.clone();
        move |_| {
            let navigate = navigate.clone();
            leptos::task::spawn_local(async move {
                // Groups with children also ask whether to delete those (upstream deleteChildrenMonitors).
                let Some(delete_children) = confirm_delete(&[id]).await else {
                    return;
                };
                match state::delete_monitor(id, delete_children).await {
                    Ok(()) => {
                        toast_success(t("successDeleted"));
                        navigate("/dashboard", NavigateOptions::default());
                    }
                    Err(e) => toast_error(e),
                }
            });
        }
    };

    let clear = move |what: &'static str| {
        leptos::task::spawn_local(async move {
            let msg = if what == "events" {
                t("clearEventsMsg")
            } else {
                t("clearHeartbeatsMsg")
            };
            if !confirm(msg).await {
                return;
            }
            match api::delete(&format!("/api/monitors/{id}/{what}")).await {
                Ok(()) => {
                    if what == "heartbeats" {
                        s.heartbeats.update(|h| {
                            h.remove(&id);
                        });
                        s.status_rev.update(|r| *r += 1);
                    }
                    s.important_live
                        .update(|v| v.retain(|b| b.monitor_id != id));
                    events_rev.update(|r| *r += 1);
                }
                Err(e) => toast_error(e),
            }
        });
    };

    let stat = |title: String, sub: String, value: String| {
        view! {
            <div class="stat">
                <h4>{title}</h4>
                <p class="text-muted">"("{sub}")"</p>
                <span class="num">{value}</span>
            </div>
        }
    };

    // Push monitors: code examples (upstream getPushExample), fetched once the box is opened.
    let show_examples = RwSignal::new(false);
    let language = RwSignal::new("javascript-fetch".to_string());
    let languages = LocalResource::new(move || {
        let on = show_examples.get();
        async move {
            if !on {
                return vec![];
            }
            api::get::<Vec<Value>>("/api/push-examples")
                .await
                .unwrap_or_default()
        }
    });
    let example = LocalResource::new(move || {
        let (on, lang) = (show_examples.get(), language.get());
        async move {
            if !on {
                return String::new();
            }
            match api::get::<Value>(&format!("/api/monitors/{id}/push-example?language={lang}"))
                .await
            {
                Ok(v) => v["code"].as_str().unwrap_or_default().to_string(),
                Err(e) => e,
            }
        }
    });

    let show_cert = RwSignal::new(false);
    let show_badge = RwSignal::new(false);
    let show_screenshot = RwSignal::new(false);
    // Loaded again per beat, like upstream's screenshot URL.
    let screenshot_path = Memo::new(move |_| {
        monitor.get().filter(|m| m.kind == "real-browser")?;
        let time = last.get().map(|b| b.time.timestamp_millis()).unwrap_or(0);
        Some(format!("/api/monitors/{id}/screenshot?time={time}"))
    });
    let screenshot_url = LocalResource::new(move || {
        let path = screenshot_path.get();
        async move { api::image_url(&path?).await }
    });
    let screenshot = move || screenshot_url.get().flatten();
    let revoke = |url: Option<String>| url.map(|u| web_sys::Url::revoke_object_url(&u));
    Effect::new(move |old: Option<Option<String>>| {
        let new = screenshot();
        revoke(old.flatten().filter(|u| new.as_ref() != Some(u)));
        new
    });
    on_cleanup(move || {
        revoke(screenshot_url.try_get_untracked().flatten().flatten());
    });
    // Latest saved response body (monitor option "save response"): newest live beat first, then the events page.
    let saved_response = move || {
        beats
            .with(|b| {
                b.iter()
                    .rev()
                    .find_map(|b| b.response.clone().map(|r| (b.time, r)))
            })
            .or_else(|| {
                events.get().and_then(|p| {
                    p.items
                        .iter()
                        .find_map(|b| b.response.clone().map(|r| (b.time, r)))
                })
            })
    };

    move || {
        let Some(m) = monitor.get() else {
            return view! { <div class="shadow-box">{move || if s.loaded.get() { t("Monitor not found") } else { "…".into() }}</div> }
                .into_any();
        };
        let is_group = m.kind == "group";
        let kind = m.kind.clone();
        let parent = m.parent_id.and_then(|p| {
            s.monitors
                .with_untracked(|ms| ms.get(&p).map(|g| (g.id, g.name.clone())))
        });
        let tg = target(&m);
        let target_main = match tg.href.clone() {
            Some(href) => view! { <a href=href target="_blank" rel="noopener noreferrer">{tg.text.clone()}</a> }.into_any(),
            None => tg.text.clone().into_any(),
        };
        let push_url = m.push_token.clone().filter(|_| kind == "push").map(|tok| {
            format!(
                "{}/api/push/{tok}?status=up&msg=OK&ping=",
                state::base_url()
            )
        });
        let active = m.active;
        let delete = delete.clone();
        let name = m.name.clone();
        view! {
            <div class="monitor-detail">
                {parent.map(|(pid, name)| view! { <A href=format!("/dashboard/{pid}")>{name}</A> })}
                <h1>{m.name.clone()}<span class="monitor-id">"#"{m.id}</span></h1>
                {m.description.clone().filter(|d| !d.is_empty()).map(|d| view! { <div class="description"><PlainText text=d/></div> })}
                <div class="tags">
                    {m.tags.iter().map(|tg| view! { <TagBadge name=tg.name.clone() color=tg.color.clone() value=tg.value.clone()/> }).collect::<Vec<_>>()}
                </div>
                <p class="url">
                    {target_main}
                    {tg.extra.into_iter().filter(|(_, v)| !v.is_empty()).map(|(label, v)| view! {
                        <br/>{t(label)}": "<span class="keyword">{v}</span>
                    }).collect::<Vec<_>>()}
                </p>
                {push_url.map(|url| {
                    let copy = url.clone();
                    view! {
                        <div class="input-group push-url mb-3">
                            <input class="form-control" readonly aria-label=t("PushUrl") prop:value=url/>
                            <button type="button" class="btn btn-outline" title=t("Copy to Clipboard")
                                on:click=move |_| state::copy_text(&copy)><Icon name="copy"/></button>
                        </div>
                    }
                })}

                <div class="functions btn-row">
                    {if active {
                        view! { <button type="button" class="btn btn-normal" on:click=move |_| action("pause", "successPaused")>
                            <Icon name="pause"/>" "{t("Pause")}</button> }.into_any()
                    } else {
                        view! { <button type="button" class="btn btn-primary" on:click=move |_| action("resume", "successResumed")>
                            <Icon name="play"/>" "{t("Resume")}</button> }.into_any()
                    }}
                    <A href=format!("/edit/{id}") attr:class="btn btn-normal"><Icon name="edit"/>" "{t("Edit")}</A>
                    <A href=format!("/clone/{id}") attr:class="btn btn-normal"><Icon name="clone"/>" "{t("Clone")}</A>
                    {(!is_group).then(|| view! {
                        <button type="button" class="btn btn-normal" on:click=move |_| show_badge.set(true)>
                            <Icon name="external"/>" "{t("Badge URL")}</button>
                    })}
                    <button type="button" class="btn btn-danger" on:click=delete><Icon name="trash"/>" "{t("Delete")}</button>
                </div>

                <div class="shadow-box detail-bar">
                    <div class="detail-bar-beats">
                        <HeartbeatBar beats=beats interval=m.interval/>
                        <span class="word">{tf("checkEverySecond", &[&m.interval.to_string()])}" ("{human_secs(m.interval)}")"</span>
                    </div>
                    <span class=move || format!("badge rounded-pill big-badge bg-{}", header_status().0)>{move || header_status().1}</span>
                </div>

                {(kind == "push").then(|| view! {
                    <div class="shadow-box big-padding">
                        <a href="#" on:click=move |e| { e.prevent_default(); show_examples.update(|v| *v = !*v); }>{t("pushViewCode")}</a>
                        <Show when=move || show_examples.get()>
                            <select class="form-select mt-3" aria-label=move || t("programmingLanguages")
                                on:change=move |e| language.set(event_target_value(&e))>
                                {move || languages.get().unwrap_or_default().into_iter().map(|l| {
                                    let lid = l["id"].as_str().unwrap_or_default().to_string();
                                    let selected = language.with_untracked(|cur| *cur == lid);
                                    view! { <option value=lid selected=selected>{l["name"].as_str().unwrap_or_default().to_string()}</option> }
                                }).collect::<Vec<_>>()}
                            </select>
                            <pre class="code mt-3">{move || example.get().unwrap_or_default()}</pre>
                        </Show>
                    </div>
                })}

                <div class="shadow-box big-padding text-center stats">
                    {(!is_group).then(|| view! {
                        {move || stat(t("Response"), t("Current"), fmt_ping(last.get().and_then(|b| b.ping)))}
                        {move || stat(t("Avg. Response"), tn("hours", 24), fmt_ping(uptime.get().and_then(|u| u.avg_ping_24h)))}
                    })}
                    {move || stat(t("Uptime"), tn("hours", 24), format_uptime(uptime.get().map(|u| u.uptime_24h)))}
                    {move || stat(t("Uptime"), tn("days", 30), format_uptime(uptime.get().map(|u| u.uptime_30d)))}
                    {move || stat(t("Uptime"), tn("years", 1), format_uptime(uptime.get().map(|u| u.uptime_1y)))}
                    {move || uptime.get().and_then(|u| u.cert_expiry_days.map(|d| (d, u))).map(|(d, u)| {
                        let expires = u.cert_chain.first().and_then(|c| c.valid_to).map(|d| fmt_datetime(&d)).unwrap_or_default();
                        let sub = if u.cert_valid == Some(false) { t("Invalid") } else { expires.get(..10).unwrap_or_default().to_string() };
                        view! {
                            <div class="stat">
                                <h4>{t("Cert Exp.")}</h4>
                                <p class="text-muted" class:text-danger=u.cert_valid == Some(false)>{(!sub.is_empty()).then(|| format!("({sub})"))}</p>
                                <span class="num" class:text-danger=d < 7>
                                    <a href="#" on:click=move |e| { e.prevent_default(); show_cert.set(true); }>{tn("days", d)}</a>
                                </span>
                            </div>
                        }
                    })}
                    {move || domain_info.get().flatten().map(|d| view! {
                        <div class="stat">
                            <h4>{t("labelDomainExpiry")}</h4>
                            <p class="text-muted">{format!("({})", crate::components::format::fmt_iso(&d.expires_on).get(..10).unwrap_or_default())}</p>
                            <span class="num">{tn("days", d.days_remaining)}</span>
                        </div>
                    })}
                </div>

                {(!is_group).then(|| view! { <div class="shadow-box"><PingChart monitor_id=id/></div> })}

                {(kind == "real-browser").then(|| view! {
                    <div class="shadow-box">
                        <img class="screenshot" src=screenshot alt=t("screenshot of the website")
                            on:click=move |_| show_screenshot.set(true)/>
                    </div>
                })}

                {move || saved_response().map(|(time, body)| view! {
                    <details class="shadow-box saved-response">
                        <summary>{t("Saved Response")}" ("{fmt_datetime(&time)}")"</summary>
                        <pre class="code mt-2">{body}</pre>
                    </details>
                })}

                <div class="shadow-box table-wrapper">
                    <div class="mb-3 text-end btn-row justify-end">
                        <span class="text-muted">{t("Clear Data")}":"</span>
                        <button type="button" class="btn btn-sm btn-outline-danger" on:click=move |_| clear("events")>
                            <Icon name="eraser"/>" "{t("Events")}
                        </button>
                        <button type="button" class="btn btn-sm btn-outline-danger" on:click=move |_| clear("heartbeats")>
                            <Icon name="eraser"/>" "{t("Heartbeats")}
                        </button>
                    </div>
                    <EventsTable beats=Signal::derive(move || events.get().map(|p| p.items).unwrap_or_default())/>
                    <Pager page=page total=Signal::derive(move || events.get().map(|p| p.total.max(0) as usize).unwrap_or(0))/>
                </div>

                <Modal show=show_cert title=Signal::derive(|| t("Certificate Info")) class="modal-lg">
                    <p>
                        {move || t("Certificate Chain:")}" "
                        {move || match uptime.get().and_then(|u| u.cert_valid) {
                            Some(true) => view! { <span class="badge bg-primary">{t("Valid")}</span> }.into_any(),
                            Some(false) => view! { <span class="badge bg-danger">{t("Invalid")}</span> }.into_any(),
                            None => ().into_any(),
                        }}
                    </p>
                    {move || uptime.get().map(|u| cert_path(u.cert_chain))}
                    {move || uptime.get().map(|u| u.cert_chain).unwrap_or_default().into_iter().map(cert_row).collect::<Vec<_>>()}
                </Modal>
                <Modal show=show_screenshot title=Signal::derive(|| t("Browser Screenshot")) class="modal-lg">
                    <img class="screenshot-full" src=screenshot alt=move || t("screenshot of the website")/>
                </Modal>
                <BadgeDialog show=show_badge monitor_id=id name=name/>
            </div>
        }
        .into_any()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cert_common_names() {
        assert_eq!(common_name("CN=example.com, O=Example"), "example.com");
        assert_eq!(common_name("O=Example, CN=Root CA"), "Root CA");
        assert_eq!(common_name("Example"), "Example");
    }

    #[test]
    fn password_is_hidden() {
        assert_eq!(
            filter_password("https://bob:secret@example.com/x"),
            "https://bob:****@example.com/x"
        );
        assert_eq!(
            filter_password("https://example.com/a@b"),
            "https://example.com/a@b"
        );
        assert_eq!(filter_password("plain"), "plain");
        assert_eq!(filter_password("https://h:8080/a@b"), "https://h:8080/a@b");
    }

    #[test]
    fn passwords_with_odd_characters_stay_hidden() {
        assert_eq!(
            filter_password("https://bob:p@ss@example.com/x"),
            "https://bob:****@example.com/x"
        );
        assert_eq!(
            safe_conn("mongodb://u:p/a?s@s@db.example:27017/app?authSource=admin&password=x"),
            "mongodb://u:****@db.example:27017/app"
        );
        assert_eq!(
            safe_conn("redis://:secret@cache:6379"),
            "redis://:****@cache:6379"
        );
        assert_eq!(
            safe_conn("postgres://db/app?password=x"),
            "postgres://db/app"
        );
        assert_eq!(
            safe_conn("Server=db,1433;Database=app;User Id=sa;Password=s3cret;Encrypt=true"),
            "Server=db,1433;Database=app;User Id=sa;Password=****;Encrypt=true"
        );
    }

    #[test]
    fn targets_per_type() {
        let mon = |kind: &str, cfg: serde_json::Value| Monitor {
            kind: kind.into(),
            url: Some("https://u:pw@example.com".into()),
            hostname: Some("host.example".into()),
            port: Some(53),
            config: cfg.as_object().cloned().unwrap_or_default(),
            ..Default::default()
        };
        let tg = target(&mon(
            "keyword",
            serde_json::json!({"keyword": "ok", "invertKeyword": true}),
        ));
        assert_eq!(tg.text, "https://u:****@example.com");
        assert_eq!(tg.href.as_deref(), Some("https://u:pw@example.com"));
        assert_eq!(tg.extra, vec![("Keyword", "ok ↧".to_string())]);
        let tg = target(&mon(
            "dns",
            serde_json::json!({"dns_resolve_type": "A", "dns_resolve_server": "1.1.1.1"}),
        ));
        assert_eq!(tg.text, "[A] host.example");
        assert_eq!(tg.extra, vec![("Resolver Server", "1.1.1.1".to_string())]);
        assert_eq!(
            target(&mon("mqtt", serde_json::json!({"mqttTopic": "a/b"}))).text,
            "MQTT: host.example:53/a/b"
        );
        let tg = target(&mon(
            "postgres",
            serde_json::json!({"databaseConnectionString": "postgres://u:pw@db/app"}),
        ));
        assert_eq!(
            (tg.text.as_str(), tg.href),
            ("postgres://u:****@db/app", None)
        );
        assert_eq!(
            target(&mon("push", serde_json::json!({}))),
            Target::default()
        );
        let tg = target(&mon(
            "globalping",
            serde_json::json!({"subtype": "ping", "hostname": "gp.example", "port": 443, "location": "EU"}),
        ));
        assert_eq!(tg.text, "gp.example:443");
        assert_eq!(tg.extra, vec![("Location", "EU".to_string())]);
        let tg = target(&mon("globalping", serde_json::json!({"subtype": "http"})));
        assert_eq!(tg.href.as_deref(), Some("https://u:pw@example.com"));
    }

    #[test]
    fn human_seconds() {
        assert_eq!(human_secs(90), "1m 30s");
        assert_eq!(human_secs(86400 + 60), "1d 1m");
        assert_eq!(human_secs(0), "0s");
    }
}
