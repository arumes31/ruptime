//! Notification provider `teams`. Upstream: server/notification-providers/teams.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{
    SENT, cfg_bool, cfg_str, extract_address, icon_url, post_json, status,
};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Monitor, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::{local_time, monitor_url};

pub struct Teams;

fn status_message(status: Option<Status>, name: Option<&str>, symbol: bool) -> String {
    let name = name.unwrap_or("undefined");
    match status {
        Some(Status::Down) => format!("{}[{name}] went down", if symbol { "🔴 " } else { "" }),
        Some(Status::Up) => format!("{}[{name}] is back online", if symbol { "✅ " } else { "" }),
        _ => "Notification".into(),
    }
}

fn style(status: Option<Status>) -> &'static str {
    match status {
        Some(Status::Down) => "attention",
        Some(Status::Up) => "good",
        _ => "emphasis",
    }
}

/// Upstream `_notificationPayloadFactory`.
fn payload(
    msg: Option<&str>,
    status: Option<Status>,
    monitor: Option<&Monitor>,
    time: Option<(String, String)>,
    dashboard_url: Option<String>,
    enable_tags: bool,
    icon: Option<String>,
) -> Value {
    let monitor_url = extract_address(monitor);
    let name = monitor.map(|m| m.name.as_str());
    let mut facts = vec![];
    let mut actions = vec![];
    if let Some(u) = dashboard_url {
        actions.push(json!({"type": "Action.OpenUrl", "title": "Visit ruptime", "url": u}));
    }
    if let Some(m) = msg.filter(|m| !m.is_empty()) {
        facts.push(json!({"title": "Description", "value": m}));
    }
    if let Some(n) = name.filter(|n| !n.is_empty()) {
        facts.push(json!({"title": "Monitor", "value": n}));
    }
    if !monitor_url.is_empty() && monitor_url != "https://" {
        facts.push(json!({"title": "URL", "value": format!("[{monitor_url}]({monitor_url})")}));
        actions.push(
            json!({"type": "Action.OpenUrl", "title": "Visit Monitor URL", "url": monitor_url}),
        );
    }
    if let Some((tz, local)) = time.filter(|(_, l)| !l.is_empty()) {
        let tz = if tz.is_empty() {
            String::new()
        } else {
            format!(" ({tz})")
        };
        facts.push(json!({"title": "Time", "value": format!("{local}{tz}")}));
    }
    // The server's icon (`<Primary Base URL>/icon.png`) as a column of its own; without a base URL the column is empty.
    let icon_column = icon.map_or_else(
        || json!({"type": "Column", "width": "auto", "items": []}),
        |u| {
            json!({
                "type": "Column",
                "width": "auto",
                "verticalContentAlignment": "Center",
                "items": [{"type": "Image", "width": "32px", "style": "Person", "url": u, "altText": "ruptime Logo"}],
            })
        },
    );
    let mut body = vec![
        json!({
            "type": "Container",
            "verticalContentAlignment": "Center",
            "items": [{
                "type": "ColumnSet",
                "style": style(status),
                "columns": [
                    icon_column,
                    {
                        "type": "Column",
                        "width": "stretch",
                        "items": [
                            {
                                "type": "TextBlock",
                                "size": "Medium",
                                "weight": "Bolder",
                                "text": format!("**{}**", status_message(status, name, false)),
                            },
                            {
                                "type": "TextBlock",
                                "size": "Small",
                                "weight": "Default",
                                "text": "ruptime Alert",
                                "isSubtle": true,
                                "spacing": "None",
                            },
                        ],
                    },
                ],
            }],
        }),
        json!({"type": "FactSet", "separator": false, "facts": facts}),
    ];
    if let Some(m) = monitor.filter(|m| enable_tags && !m.tags.is_empty()) {
        let items: Vec<Value> = m
            .tags
            .iter()
            .map(|t| {
                let text = if t.value.is_empty() {
                    t.name.clone()
                } else {
                    format!("{}: {}", t.name, t.value)
                };
                json!({"type": "Badge", "text": text, "size": "Medium", "style": "Accent"})
            })
            .collect();
        body.push(json!({
            "type": "Container",
            "layouts": [{
                "type": "Layout.Flow",
                "columnSpacing": "Small",
                "rowSpacing": "Small",
                "horizontalItemsAlignment": "Left",
            }],
            "items": items,
        }));
    }
    // upstream checks `if (actions)`, which is always true
    body.push(json!({"type": "ActionSet", "actions": actions}));
    json!({
        "type": "message",
        "summary": status_message(status, name, true),
        "attachments": [{
            "contentType": "application/vnd.microsoft.card.adaptive",
            "contentUrl": "",
            "content": {
                "type": "AdaptiveCard",
                "body": body,
                "$schema": "http://adaptivecards.io/schemas/adaptive-card.json",
                "version": "1.5",
            },
        }],
    })
}

#[async_trait]
impl Notifier for Teams {
    fn id(&self) -> &'static str {
        "teams"
    }
    fn name(&self) -> &'static str {
        "Microsoft Teams"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("webhookUrl", "Webhook URL").required(),
            Field::bool("teamsEnableTags", "Include tags")
                .help("If enabled, the message will include the monitor tags."),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let url = cfg_str(config, "webhookUrl");
        let body = match &ctx.heartbeat {
            None => payload(Some(&ctx.msg), None, None, None, None, false, icon_url(ctx)),
            Some(hb) => payload(
                Some(if hb.msg.is_empty() { "N/A" } else { &hb.msg }),
                status(ctx),
                ctx.monitor.as_ref(),
                local_time(ctx),
                monitor_url(ctx),
                cfg_bool(config, "teamsEnableTags"),
                icon_url(ctx),
            ),
        };
        post_json(&ctx.http, &url, &body).await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use ruptime_plugin::ruptime_core::MonitorTag;

    #[tokio::test]
    async fn test_message() {
        let m = mock(200, "1").await;
        let c = cfg(json!({"webhookUrl": format!("{}/hook", m.url)}));
        assert_eq!(
            Teams.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/hook"));
        let j = r.json();
        assert_eq!(j["summary"], "Notification");
        let body = &j["attachments"][0]["content"]["body"];
        assert_eq!(body[0]["items"][0]["style"], "emphasis");
        assert_eq!(
            body[1]["facts"],
            json!([{"title": "Description", "value": "ruptime Testing"}])
        );
        assert_eq!(body[2], json!({"type": "ActionSet", "actions": []}));
    }

    #[tokio::test]
    async fn down_with_tags() {
        let m = mock(200, "1").await;
        let c = cfg(json!({"webhookUrl": format!("{}/hook", m.url), "teamsEnableTags": true}));
        let mut ctx = ctx_down();
        if let Some(mon) = ctx.monitor.as_mut() {
            mon.tags = vec![
                MonitorTag {
                    name: "env".into(),
                    value: "prod".into(),
                    ..Default::default()
                },
                MonitorTag {
                    name: "web".into(),
                    ..Default::default()
                },
            ];
        }
        Teams.send(&c, &ctx).await.ok();
        let j = m.one().json();
        assert_eq!(j["summary"], "🔴 [My Site] went down");
        let body = &j["attachments"][0]["content"]["body"];
        assert_eq!(body[0]["items"][0]["style"], "attention");
        assert_eq!(
            body[0]["items"][0]["columns"][1]["items"][0]["text"],
            "**[My Site] went down**"
        );
        assert_eq!(
            body[1]["facts"],
            json!([
                {"title": "Description", "value": "connection refused"},
                {"title": "Monitor", "value": "My Site"},
                {"title": "URL", "value": "[https://example.com](https://example.com)"},
                {"title": "Time", "value": "2026-01-02 03:04:05 (UTC)"},
            ])
        );
        assert_eq!(body[2]["items"][0]["text"], "env: prod");
        assert_eq!(body[2]["items"][1]["text"], "web");
        assert_eq!(
            body[3]["actions"][0]["url"],
            "https://ruptime.example/dashboard/7"
        );
        assert_eq!(body[3]["actions"][1]["url"], "https://example.com");
    }

    #[tokio::test]
    async fn up_style() {
        let m = mock(200, "1").await;
        let c = cfg(json!({"webhookUrl": format!("{}/hook", m.url)}));
        Teams.send(&c, &ctx_up()).await.ok();
        let j = m.one().json();
        assert_eq!(j["summary"], "✅ [My Site] is back online");
        assert_eq!(
            j["attachments"][0]["content"]["body"][0]["items"][0]["style"],
            "good"
        );
    }
}
