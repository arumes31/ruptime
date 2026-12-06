//! Notification provider `Whatsapp360messenger`. Upstream: server/notification-providers/360messenger.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_bool, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Monitor};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct P360messenger;

const BASE: &str = "https://api.360messenger.com";

/// Upstream `applyTemplate`: plain string replacement, not Liquid.
fn apply_template(template: &str, msg: &str, monitor: Option<&Monitor>) -> String {
    let mut r = template.to_string();
    if let Some(m) = monitor {
        r = r
            .replace("{{ monitorJSON['name'] }}", &m.name)
            .replace("{{ monitorJSON['url'] }}", m.url.as_deref().unwrap_or(""));
    }
    r = r.replace("{{ msg }}", msg);
    let (open, close) = ("{% if monitorJSON %}", "{% endif %}");
    let mut out = String::new();
    let mut rest = r.as_str();
    while let Some(i) = rest.find(open) {
        let after = &rest[i + open.len()..];
        let Some(j) = after.find(close) else { break };
        out.push_str(&rest[..i]);
        if monitor.is_some() {
            out.push_str(&after[..j]);
        }
        rest = &after[j + close.len()..];
    }
    out.push_str(rest);
    out
}

fn split_list(s: &str) -> Vec<String> {
    s.split([';', ','])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

fn group_ids(config: &JsonMap) -> Vec<String> {
    let raw = match config.get("Whatsapp360messengerGroupIds") {
        Some(v)
            if !matches!(v, Value::Null) && cfg_bool(config, "Whatsapp360messengerGroupIds") =>
        {
            v.clone()
        }
        _ => config
            .get("Whatsapp360messengerGroupId")
            .cloned()
            .unwrap_or(Value::Null),
    };
    match raw {
        Value::Array(a) => a
            .iter()
            .map(|g| match g {
                Value::String(s) => s.trim().to_string(),
                Value::Object(o) => match o.get("id") {
                    Some(Value::String(s)) => s.trim().to_string(),
                    Some(v @ Value::Number(_)) => v.to_string(),
                    _ => String::new(),
                },
                _ => String::new(),
            })
            .filter(|g| !g.is_empty())
            .collect(),
        Value::String(s) => split_list(&s),
        _ => vec![],
    }
}

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let mut message = ctx.msg.clone();
    if cfg_bool(config, "Whatsapp360messengerUseTemplate")
        && let Some(t) = cfg_opt(config, "Whatsapp360messengerTemplate")
    {
        message = apply_template(&t, &ctx.msg, ctx.monitor.as_ref());
    }
    let recipients = split_list(&cfg_str(config, "Whatsapp360messengerRecipient"));
    // Switching "send to groups" off drops the groups, as upstream's form does; configs without
    // the switch (imported ones) keep theirs.
    let groups = if config.get("Whatsapp360messengerEnableGroups") == Some(&Value::Bool(false)) {
        vec![]
    } else {
        group_ids(config)
    };
    if recipients.is_empty() && groups.is_empty() {
        anyhow::bail!("No recipient or group specified");
    }
    let auth = format!(
        "Bearer {}",
        cfg_str(config, "Whatsapp360messengerAuthToken")
    );
    let post = |path: &str, body: Value| {
        nu::send(
            ctx.http
                .post(format!("{base}{path}"))
                .header("Accept", "application/json")
                .header("Authorization", auth.clone())
                .json(&body),
        )
    };
    for r in &recipients {
        post(
            "/v2/sendMessage",
            json!({"phonenumber": r, "text": message}),
        )
        .await?;
    }
    for g in &groups {
        post("/v2/sendGroup", json!({"groupId": g, "text": message})).await?;
    }
    let ok = nu::SENT;
    Ok(match (recipients.len(), groups.len()) {
        (0, g) => format!("{ok} (Sent to {g} group(s))"),
        (r, 0) => format!("{ok} (Sent to {r} recipient(s))"),
        (r, g) => format!("{ok} (Sent to {r} recipient(s) and {g} group(s))"),
    })
}

#[async_trait]
impl Notifier for P360messenger {
    fn id(&self) -> &'static str {
        "Whatsapp360messenger"
    }
    fn name(&self) -> &'static str {
        "WhatsApp (360messenger)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("Whatsapp360messengerAuthToken", "360messenger API Key")
                .required()
                .help("You can get your 360messenger API key from https://360messenger.com/en/uptime-kuma."),
            Field::text("Whatsapp360messengerRecipient", "Recipient phone number(s)")
                .placeholder("447488888888, 447499999999")
                .help("Enter one or more phone numbers in international format without a leading plus (e.g. 447488888888). Separate multiple numbers with commas."),
            Field::bool("Whatsapp360messengerEnableGroups", "Enable sending to WhatsApp group(s)"),
            // shortcut: upstream loads the group list from the 360messenger API into a multi-select; here IDs are typed, comma separated
            Field::text("Whatsapp360messengerGroupIds", "WhatsApp groups")
                .help("Group ID(s), comma separated. The IDs of your WhatsApp groups are listed by the 360messenger API: GET https://api.360messenger.com/v2/groupChat/getGroupList with the header \"Authorization: Bearer <API key>\".")
                .show_when("Whatsapp360messengerEnableGroups", &["true"]),
            Field::bool("Whatsapp360messengerUseTemplate", "Custom message template")
                .help("Enable a custom message template instead of the default message."),
            Field::textarea("Whatsapp360messengerTemplate", "Message template")
                .required()
                .show_when("Whatsapp360messengerUseTemplate", &["true"])
                .placeholder("ruptime Alert{% if monitorJSON %} - {{ monitorJSON['name'] }}{% endif %}\n{{ msg }}"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        send_to(BASE, config, ctx).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn recipients_and_groups() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"Whatsapp360messengerAuthToken": "k", "Whatsapp360messengerRecipient": "111; 222,",
            "Whatsapp360messengerGroupIds": [{"id": "g1", "label": "g1 - x"}, "g2"]}),
        );
        let r = send_to(&m.url, &c, &test_ctx()).await;
        assert_eq!(
            r.ok().as_deref(),
            Some("Sent Successfully. (Sent to 2 recipient(s) and 2 group(s))")
        );
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/v2/sendMessage")
        );
        assert_eq!(r[0].header("authorization"), "Bearer k");
        assert_eq!(
            r[0].json(),
            json!({"phonenumber": "111", "text": "Test message"})
        );
        assert_eq!(r[1].json()["phonenumber"], "222");
        assert_eq!(
            (r[2].path(), r[2].json()),
            (
                "/v2/sendGroup",
                json!({"groupId": "g1", "text": "Test message"})
            )
        );
        assert_eq!(r[3].json()["groupId"], "g2");
    }

    #[tokio::test]
    async fn template_on_down() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"Whatsapp360messengerAuthToken": "k", "Whatsapp360messengerGroupId": "g9",
            "Whatsapp360messengerUseTemplate": true,
            "Whatsapp360messengerTemplate": "Alert{% if monitorJSON %} - {{ monitorJSON['name'] }}{% endif %}\n{{ msg }}"}),
        );
        assert_eq!(
            send_to(&m.url, &c, &down_ctx()).await.ok().as_deref(),
            Some("Sent Successfully. (Sent to 1 group(s))")
        );
        assert_eq!(
            m.one().json()["text"],
            "Alert - My Site\n[My Site] [🔴 Down] beat msg"
        );
        assert_eq!(
            apply_template("A{% if monitorJSON %} x{% endif %}", "m", None),
            "A"
        );
    }

    #[tokio::test]
    async fn requires_target() {
        let e = send_to("http://127.0.0.1:1", &cfg(json!({})), &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("No recipient or group specified"));
    }
    #[tokio::test]
    async fn groups_switch_off_drops_groups() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"Whatsapp360messengerAuthToken": "k", "Whatsapp360messengerRecipient": "111",
            "Whatsapp360messengerGroupIds": "g1,g2", "Whatsapp360messengerEnableGroups": false}),
        );
        assert_eq!(
            send_to(&m.url, &c, &test_ctx()).await.ok().as_deref(),
            Some("Sent Successfully. (Sent to 1 recipient(s))")
        );
        assert_eq!(m.requests().len(), 1);
    }
}
