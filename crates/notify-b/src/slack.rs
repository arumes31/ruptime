//! Notification provider `slack`. Upstream: server/notification-providers/slack.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{
    self as nu, SENT, cfg_bool, cfg_str, cfg_template, extract_address, is_up, post_json,
    render_template,
};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::{copy_keys, local_time, monitor_url};

pub struct Slack;

/// `{text, channel, username, icon_emoji}` (missing config keys are left out, like JS `undefined`).
fn base(config: &JsonMap, text: &str) -> JsonMap {
    let mut d = JsonMap::new();
    d.insert("text".into(), json!(text));
    copy_keys(
        &mut d,
        config,
        &[
            ("channel", "slackchannel"),
            ("username", "slackusername"),
            ("icon_emoji", "slackiconemo"),
        ],
    );
    d
}

/// npm `is-url`: `^(?:\w+:)?\/\/([^\s\.]+\.\S{2}|localhost[\:?\d]*)\S*$`.
fn is_url(s: &str) -> bool {
    if s.chars().any(char::is_whitespace) {
        return false;
    }
    let rest = match s.split_once("//") {
        Some(("", r)) => r,
        Some((scheme, r))
            if scheme.ends_with(':')
                && scheme[..scheme.len() - 1]
                    .chars()
                    .all(|c| c.is_alphanumeric() || c == '_')
                && scheme.len() > 1 =>
        {
            r
        }
        _ => return false,
    };
    if rest.starts_with("localhost") {
        return true;
    }
    // first label (no dots) must be non-empty and followed by a dot and at least 2 more chars
    match rest.split_once('.') {
        Some((label, after)) => !label.is_empty() && after.chars().count() >= 2,
        None => false,
    }
}

/// Upstream `buildActions`.
fn actions(ctx: &NotifyContext) -> Vec<Value> {
    let mut actions = vec![];
    if let Some(u) = monitor_url(ctx) {
        actions.push(json!({"type": "button", "text": {"type": "plain_text", "text": "Visit ruptime"}, "value": "ruptime", "url": u}));
    }
    let address = extract_address(ctx.monitor.as_ref());
    // `new URL()` normalizes the address, like upstream
    if is_url(&address)
        && let Ok(u) = url::Url::parse(&address)
    {
        actions.push(json!({"type": "button", "text": {"type": "plain_text", "text": "Visit site"}, "value": "Site", "url": u.as_str()}));
    }
    actions
}

/// Upstream `monitorJSON.path.slice(0, -1).join(" / ")`: the parent groups, "" for top-level monitors.
fn group_path(ctx: &NotifyContext) -> String {
    ctx.monitor
        .as_ref()
        .and_then(nu::group_path)
        .unwrap_or_default()
        .to_string()
}

/// Upstream `buildBlocks`.
fn blocks(ctx: &NotifyContext, title: &str, msg: &str, group: &str) -> Vec<Value> {
    let (tz, local) = local_time(ctx).unwrap_or_default();
    let mut blocks = vec![json!({"type": "header", "text": {"type": "plain_text", "text": title}})];
    if !group.is_empty() {
        blocks.push(json!({"type": "context", "elements": [{"type": "mrkdwn", "text": format!("_{group}_")}]}));
    }
    blocks.extend([json!({"type": "section", "fields": [
        {"type": "mrkdwn", "text": format!("*Message*\n{msg}")},
        {"type": "mrkdwn", "text": format!("*Time ({tz})*\n{local}")},
    ]})]);
    let actions = actions(ctx);
    if !actions.is_empty() {
        blocks.push(json!({"type": "actions", "elements": actions}));
    }
    blocks
}

#[async_trait]
impl Notifier for Slack {
    fn id(&self) -> &'static str {
        "slack"
    }
    fn name(&self) -> &'static str {
        "Slack"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("slackwebhookURL", "Webhook URL").required(),
            Field::text("slackusername", "Username").help(
                "Changes the display name of the message sender. If you want to mention someone, include it in the friendly name instead.",
            ),
            Field::text("slackiconemo", "Icon Emoji"),
            Field::text("slackchannel", "Channel Name"),
            Field::bool("slackrichmessage", "Send rich messages"),
            Field::bool("slackIncludeGroupName", "Include monitor group name").default_value(true).help(
                "If enabled, the monitor group path will be included in notifications to help distinguish monitors with the same name across different groups.",
            ),
            Field::bool("slackUseTemplate", "Use custom message template").help(
                "If enabled, the message will be sent using a custom template. You can use Liquid templating to include monitor group information via monitorJSON.path or monitorJSON.pathName.",
            ),
            Field::textarea("slackTemplate", "Message Template")
                .required()
                .placeholder(
                    "ruptime Alert{% if monitorJSON %} - {{ monitorJSON['name'] }}{% endif %}\n{{ msg }}",
                )
                .show_when("slackUseTemplate", &["true"]),
            Field::bool("slackchannelnotify", "Notify Channel").help(
                "Notify channel will trigger a desktop or mobile notification for all members of the channel, whether their availability is set to active or away.",
            ),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let url = cfg_str(config, "slackwebhookURL");
        let mut msg = ctx.msg.clone();
        if cfg_bool(config, "slackchannelnotify") {
            msg.push_str(" <!channel>");
        }
        if ctx.heartbeat.is_none() {
            post_json(&ctx.http, &url, &Value::Object(base(config, &msg))).await?;
            return Ok(SENT.into());
        }
        if cfg_bool(config, "slackUseTemplate") {
            let rendered = render_template(
                &cfg_template(config, "slackTemplate")?,
                &NotifyContext { msg, ..ctx.clone() },
            )?;
            post_json(&ctx.http, &url, &Value::Object(base(config, &rendered))).await?;
            return Ok(SENT.into());
        }
        let title = ctx
            .monitor
            .as_ref()
            .map(|m| m.name.as_str())
            .filter(|n| !n.is_empty())
            .unwrap_or("ruptime Alert");
        // `slackIncludeGroupName ?? true`
        let include_group = config
            .get("slackIncludeGroupName")
            .filter(|v| !v.is_null())
            .is_none()
            || cfg_bool(config, "slackIncludeGroupName");
        let group = if include_group {
            group_path(ctx)
        } else {
            String::new()
        };
        let mut data = base(config, &msg);
        let mut attachments = vec![];
        if cfg_bool(config, "slackrichmessage") {
            let color = if is_up(ctx) { "#2eb886" } else { "#e01e5a" };
            attachments.push(json!({"color": color, "blocks": blocks(ctx, title, &msg, &group)}));
        } else if !group.is_empty() {
            data.insert("text".into(), json!(format!("_{group}_\n{title}\n{msg}")));
        } else {
            data.insert("text".into(), json!(format!("{title}\n{msg}")));
        }
        data.insert("attachments".into(), Value::Array(attachments));
        // shortcut: upstream moves the deprecated `slackbutton` URL into the primaryBaseURL setting; providers
        // have no settings access here, so that one-time migration is left to the server.
        post_json(&ctx.http, &url, &Value::Object(data)).await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[test]
    fn is_url_matches_npm() {
        assert!(is_url("https://example.com"));
        assert!(is_url("http://localhost:3001/x"));
        assert!(is_url("//a.bc"));
        assert!(!is_url("http://myhost"));
        assert!(!is_url("example.com"));
        assert!(!is_url("https://exa mple.com"));
        assert!(!is_url(""));
    }

    #[tokio::test]
    async fn test_message() {
        let m = mock(200, "ok").await;
        let c = cfg(
            json!({"slackwebhookURL": format!("{}/services/x", m.url), "slackchannel": "#ops", "slackchannelnotify": true}),
        );
        assert_eq!(
            Slack.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/services/x"));
        assert_eq!(
            r.json(),
            json!({"text": "ruptime Testing <!channel>", "channel": "#ops"})
        );
    }

    #[tokio::test]
    async fn plain_down() {
        let m = mock(200, "ok").await;
        let c = cfg(json!({"slackwebhookURL": format!("{}/h", m.url), "slackusername": "ruptime"}));
        Slack.send(&c, &ctx_down()).await.ok();
        assert_eq!(
            m.one().json(),
            json!({"text": "My Site\n[My Site] [🔴 Down] connection refused", "username": "ruptime", "attachments": []})
        );
    }

    #[tokio::test]
    async fn rich_up() {
        let m = mock(200, "ok").await;
        let c = cfg(json!({"slackwebhookURL": format!("{}/h", m.url), "slackrichmessage": true}));
        Slack.send(&c, &ctx_up()).await.ok();
        let j = m.one().json();
        assert_eq!(j["text"], "[My Site] [✅ Up] 200 - OK");
        let a = &j["attachments"][0];
        assert_eq!(a["color"], "#2eb886");
        assert_eq!(a["blocks"][0]["text"]["text"], "My Site");
        assert_eq!(
            a["blocks"][1]["fields"][1]["text"],
            "*Time (UTC)*\n2026-01-02 03:04:05"
        );
        assert_eq!(
            a["blocks"][2]["elements"][0]["url"],
            "https://ruptime.example/dashboard/7"
        );
        assert_eq!(a["blocks"][2]["elements"][1]["url"], "https://example.com/");
    }

    #[tokio::test]
    async fn group_path_plain_and_rich() {
        let m = mock(200, "ok").await;
        let mut ctx = ctx_down();
        if let Some(mon) = ctx.monitor.as_mut() {
            mon.path_name = Some("Prod / Web / My Site".into());
        }
        let plain = cfg(json!({"slackwebhookURL": format!("{}/h", m.url)}));
        Slack.send(&plain, &ctx).await.ok();
        let rich =
            cfg(json!({"slackwebhookURL": format!("{}/h", m.url), "slackrichmessage": true}));
        Slack.send(&rich, &ctx).await.ok();
        let off =
            cfg(json!({"slackwebhookURL": format!("{}/h", m.url), "slackIncludeGroupName": false}));
        Slack.send(&off, &ctx).await.ok();
        let r = m.reqs();
        assert_eq!(
            r[0].json()["text"],
            "_Prod / Web_\nMy Site\n[My Site] [🔴 Down] connection refused"
        );
        assert_eq!(
            r[1].json()["attachments"][0]["blocks"][1],
            json!({"type": "context", "elements": [{"type": "mrkdwn", "text": "_Prod / Web_"}]})
        );
        assert_eq!(
            r[2].json()["text"],
            "My Site\n[My Site] [🔴 Down] connection refused"
        );
    }

    #[tokio::test]
    async fn template() {
        let m = mock(200, "ok").await;
        let c = cfg(
            json!({"slackwebhookURL": format!("{}/h", m.url), "slackUseTemplate": true,
            "slackTemplate": "{{name}}: {{msg}}"}),
        );
        Slack.send(&c, &ctx_down()).await.ok();
        assert_eq!(
            m.one().json()["text"],
            "My Site: [My Site] [🔴 Down] connection refused"
        );
    }
    #[tokio::test]
    async fn empty_template_is_an_error() {
        let m = mock(200, "ok").await;
        let c = cfg(json!({"slackwebhookURL": m.url, "slackUseTemplate": true}));
        let e = Slack.send(&c, &ctx_down()).await.err();
        assert_eq!(
            e.map(|e| e.to_string()).as_deref(),
            Some("The message template is empty")
        );
        assert!(m.reqs().is_empty());
    }

    #[tokio::test]
    async fn group_path_keeps_separator_inside_the_monitor_name() {
        let m = mock(200, "ok").await;
        let c = cfg(json!({"slackwebhookURL": m.url}));
        let mut ctx = ctx_down();
        if let Some(mon) = ctx.monitor.as_mut() {
            mon.name = "API / v2".into();
            mon.path_name = Some("API / v2".into());
        }
        Slack.send(&c, &ctx).await.ok();
        if let Some(mon) = ctx.monitor.as_mut() {
            mon.path_name = Some("Prod / API / v2".into());
        }
        Slack.send(&c, &ctx).await.ok();
        let r = m.reqs();
        let text = |i: usize| r[i].json()["text"].as_str().unwrap_or_default().to_string();
        assert!(text(0).starts_with("API / v2\n"), "{}", text(0));
        assert!(text(1).starts_with("_Prod_\nAPI / v2\n"), "{}", text(1));
    }
}
