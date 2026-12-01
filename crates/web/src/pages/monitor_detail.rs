//! Monitor details (upstream pages/Details.vue). OWNER: web-core agent.
use leptos::prelude::*;
use leptos_router::NavigateOptions;
use leptos_router::components::A;
use leptos_router::hooks::{use_navigate, use_params_map};
use ruptime_core::{Heartbeat, Page, UptimeSummary};

use super::dashboard::DashboardShell;
use crate::components::confirm::confirm;
use crate::components::events_table::{EventsTable, PER_PAGE, Pager};
use crate::components::format::fmt_ping;
use crate::components::heartbeat_bar::HeartbeatBar;
use crate::components::icons::Icon;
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
    let Some((auth, host)) = rest.split_once('@').filter(|(a, _)| !a.contains('/')) else {
        return url.to_string();
    };
    match auth.split_once(':') {
        Some((user, _)) => format!("{scheme}://{user}:****@{host}"),
        None => url.to_string(),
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
    // Refresh this monitor's summary when opened (live Uptime events keep it current after that).
    leptos::task::spawn_local(async move {
        if let Ok(u) = api::get::<UptimeSummary>(&format!("/api/monitors/{id}/uptime")).await {
            s.uptime.update(|m| {
                m.insert(id, u);
            });
        }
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
        Some(m) if !m.active => ("secondary", t("Paused")),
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
            let is_group =
                monitor.with_untracked(|m| m.as_ref().is_some_and(|m| m.kind == "group"));
            leptos::task::spawn_local(async move {
                let msg = if is_group {
                    t("deleteGroupMsg")
                } else {
                    t("deleteMonitorMsg")
                };
                if !confirm(msg).await {
                    return;
                }
                match api::delete(&format!("/api/monitors/{id}")).await {
                    Ok(()) => {
                        state::apply(ruptime_core::LiveEvent::MonitorDeleted { id });
                        toast_success(t("Deleted Successfully."));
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

    move || {
        let Some(m) = monitor.get() else {
            return view! { <div class="shadow-box">{move || if s.loaded.get() { t("Monitor not found") } else { "…".into() }}</div> }
                .into_any();
        };
        let is_group = m.kind == "group";
        let parent = m.parent_id.and_then(|p| {
            s.monitors
                .with_untracked(|ms| ms.get(&p).map(|g| (g.id, g.name.clone())))
        });
        let url_line = match m.kind.as_str() {
            "http" | "keyword" | "json-query" | "real-browser" | "websocket-upgrade" => m.url.clone().map(|u| {
                view! { <a href=u.clone() target="_blank" rel="noopener noreferrer">{filter_password(&u)}</a> }.into_any()
            }),
            "port" => Some(format!("TCP Port {}:{}", m.hostname.clone().unwrap_or_default(), m.port.unwrap_or_default()).into_any()),
            "ping" => Some(format!("Ping: {}", m.hostname.clone().unwrap_or_default()).into_any()),
            "push" => None,
            _ => m.hostname.clone().map(|h| h.into_any()),
        };
        let keyword = m
            .config
            .get("keyword")
            .and_then(|v| v.as_str())
            .filter(|_| m.kind == "keyword")
            .map(str::to_string);
        let active = m.active;
        let delete = delete.clone();
        view! {
            <div class="monitor-detail">
                {parent.map(|(pid, name)| view! { <A href=format!("/dashboard/{pid}")>{name}</A> })}
                <h1>{m.name.clone()}<span class="monitor-id">"#"{m.id}</span></h1>
                {m.description.clone().filter(|d| !d.is_empty()).map(|d| view! { <p class="description">{d}</p> })}
                <div class="tags">
                    {m.tags.iter().map(|tg| view! { <TagBadge name=tg.name.clone() color=tg.color.clone() value=tg.value.clone()/> }).collect::<Vec<_>>()}
                </div>
                <p class="url">{url_line}</p>
                {keyword.map(|k| view! { <p>{t("Keyword")}": "<span class="keyword">{k}</span></p> })}

                <div class="functions btn-row">
                    {if active {
                        view! { <button type="button" class="btn btn-normal" on:click=move |_| action("pause", "Paused Successfully.")>
                            <Icon name="pause"/>" "{t("Pause")}</button> }.into_any()
                    } else {
                        view! { <button type="button" class="btn btn-primary" on:click=move |_| action("resume", "Resumed Successfully.")>
                            <Icon name="play"/>" "{t("Resume")}</button> }.into_any()
                    }}
                    <A href=format!("/edit/{id}") attr:class="btn btn-normal"><Icon name="edit"/>" "{t("Edit")}</A>
                    <A href=format!("/clone/{id}") attr:class="btn btn-normal"><Icon name="clone"/>" "{t("Clone")}</A>
                    <button type="button" class="btn btn-danger" on:click=delete><Icon name="trash"/>" "{t("Delete")}</button>
                </div>

                <div class="shadow-box detail-bar">
                    <div class="detail-bar-beats">
                        <HeartbeatBar beats=beats interval=m.interval/>
                        <span class="word">{tf("checkEverySecond", &[&m.interval.to_string()])}" ("{human_secs(m.interval)}")"</span>
                    </div>
                    <span class=move || format!("badge rounded-pill big-badge bg-{}", header_status().0)>{move || header_status().1}</span>
                </div>

                <div class="shadow-box big-padding text-center stats">
                    {(!is_group).then(|| view! {
                        {move || stat(t("Response"), t("Current"), fmt_ping(last.get().and_then(|b| b.ping)))}
                        {move || stat(t("Avg. Response"), tn("hours", 24), fmt_ping(uptime.get().and_then(|u| u.avg_ping_24h)))}
                    })}
                    {move || stat(t("Uptime"), tn("hours", 24), format_uptime(uptime.get().map(|u| u.uptime_24h)))}
                    {move || stat(t("Uptime"), tn("days", 30), format_uptime(uptime.get().map(|u| u.uptime_30d)))}
                    {move || stat(t("Uptime"), tn("years", 1), format_uptime(uptime.get().map(|u| u.uptime_1y)))}
                    {move || uptime.get().and_then(|u| u.cert_expiry_days.map(|d| (d, u.cert_valid))).map(|(d, valid)| {
                        view! {
                            <div class="stat">
                                <h4>{t("Cert Exp.")}</h4>
                                <p class="text-muted">{if valid == Some(false) { t("Invalid") } else { String::new() }}</p>
                                <span class="num" class:text-danger=d < 7>{tn("days", d)}</span>
                            </div>
                        }
                    })}
                </div>

                {(!is_group).then(|| view! { <div class="shadow-box"><PingChart monitor_id=id/></div> })}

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
            </div>
        }
        .into_any()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn human_seconds() {
        assert_eq!(human_secs(90), "1m 30s");
        assert_eq!(human_secs(86400 + 60), "1d 1m");
        assert_eq!(human_secs(0), "0s");
    }
}
