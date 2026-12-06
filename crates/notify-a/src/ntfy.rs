//! Notification provider `ntfy`. Upstream: server/notification-providers/ntfy.js
use base64::Engine;
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_bool, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Ntfy;

/// Numeric config value (forms may store numbers or numeric strings); 0/missing/invalid -> None (JS falsy).
fn num(config: &JsonMap, key: &str) -> Option<i64> {
    match config.get(key) {
        Some(Value::Number(n)) => n.as_i64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    }
    .filter(|n| *n != 0)
}

#[async_trait]
impl Notifier for Ntfy {
    fn id(&self) -> &'static str {
        "ntfy"
    }
    fn name(&self) -> &'static str {
        "Ntfy"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("ntfytopic", "ntfy Topic").required(),
            Field::text("ntfyserverurl", "Server URL")
                .required()
                .default_value("https://ntfy.sh")
                .help("Server URL should not contain the nfty topic"),
            Field::number("ntfyPriority", "Priority").required().default_value(5),
            Field::number("ntfyPriorityDown", "Priority for DOWN-events").required().default_value(5),
            Field::select(
                "ntfyAuthenticationMethod",
                "Authentication Method",
                &[("none", "None"), ("usernamePassword", "Username and Password"), ("accessToken", "Access Token")],
            )
            .default_value("none"),
            Field::text("ntfyusername", "Username")
                .show_when("ntfyAuthenticationMethod", &["usernamePassword"]),
            Field::password("ntfypassword", "Password")
                .show_when("ntfyAuthenticationMethod", &["usernamePassword"]),
            Field::password("ntfyaccesstoken", "Access Token")
                .show_when("ntfyAuthenticationMethod", &["accessToken"]),
            Field::text("ntfyIcon", "Icon URL"),
            Field::text("ntfyCall", "Phone Call").placeholder("yes or +12223334444").help(
                "Make a phone call when alert fires. Set to 'yes' to use your first verified number, or enter a specific phone number (e.g. +12223334444). Requires ntfy Pro and a verified phone number.",
            ),
            Field::bool("ntfyUseTemplate", "Customize notification templates")
                .help("Enable this to customize notification titles and messages using LiquidJS templating"),
            Field::text("ntfyCustomTitle", "Custom Title Template")
                .help("Leave blank to use the default ruptime format")
                .show_when("ntfyUseTemplate", &["true"]),
            Field::textarea("ntfyCustomMessage", "Custom Message Template")
                .help("Leave blank to use the default ruptime format")
                .show_when("ntfyUseTemplate", &["true"]),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let mut req = ctx.http.post(cfg_str(config, "ntfyserverurl"));
        match cfg_str(config, "ntfyAuthenticationMethod").as_str() {
            "usernamePassword" => {
                let creds = format!(
                    "{}:{}",
                    cfg_str(config, "ntfyusername"),
                    cfg_str(config, "ntfypassword")
                );
                req = req.header(
                    "Authorization",
                    format!(
                        "Basic {}",
                        base64::engine::general_purpose::STANDARD.encode(creds)
                    ),
                );
            }
            "accessToken" => {
                req = req.header(
                    "Authorization",
                    format!("Bearer {}", cfg_str(config, "ntfyaccesstoken")),
                )
            }
            _ => {}
        }
        if let Some(call) = cfg_opt(config, "ntfyCall") {
            req = req.header("X-Call", call);
        }
        let use_template = cfg_bool(config, "ntfyUseTemplate");
        let custom_title = cfg_str(config, "ntfyCustomTitle").trim().to_string();
        let custom_message = cfg_str(config, "ntfyCustomMessage").trim().to_string();
        let render = |default: String, tpl: &str| -> anyhow::Result<String> {
            if use_template && !tpl.is_empty() {
                nu::render_template(tpl, ctx)
            } else {
                Ok(default)
            }
        };
        let monitor_name = ctx
            .monitor
            .as_ref()
            .map(|m| m.name.clone())
            .unwrap_or_default();

        // No heartbeat: test or certificate notification
        let Some(hb) = &ctx.heartbeat else {
            let name = Some(monitor_name)
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| cfg_str(config, "ntfytopic"));
            let data = json!({
                "topic": config.get("ntfytopic"),
                "title": render(format!("{name} [ruptime]"), &custom_title)?,
                "message": render(ctx.msg.clone(), &custom_message)?,
                "priority": config.get("ntfyPriority"),
                "tags": ["test_tube"],
            });
            nu::send(req.json(&data)).await?;
            return Ok(nu::SENT.into());
        };

        let mut priority = num(config, "ntfyPriority").unwrap_or(4);
        let (mut tags, status): (Vec<String>, &str) = match hb.status {
            Status::Down => {
                // defaults to max(priority + 1, 5)
                priority = num(config, "ntfyPriorityDown").unwrap_or(if priority == 5 {
                    5
                } else {
                    priority + 1
                });
                (vec!["red_circle".into()], "Down")
            }
            Status::Up => (vec!["green_circle".into()], "Up"),
            _ => (vec![], "unknown"),
        };
        if let Some(m) = &ctx.monitor {
            tags.extend(m.tags.iter().map(|t| {
                if t.value.is_empty() {
                    t.name.clone()
                } else {
                    format!("{}: {}", t.name, t.value)
                }
            }));
        }
        let hb_msg = if hb.msg.is_empty() {
            "N/A".to_string()
        } else {
            hb.msg.clone()
        };
        let mut data = json!({
            "topic": config.get("ntfytopic"),
            "message": render(hb_msg, &custom_message)?,
            "priority": priority,
            "title": render(format!("{monitor_name} {status} [ruptime]"), &custom_title)?,
            "tags": tags,
        });
        if let Some(url) = ctx
            .monitor
            .as_ref()
            .and_then(|m| m.url.clone())
            .filter(|u| !u.is_empty() && u != "https://")
        {
            data["actions"] =
                json!([{"action": "view", "label": format!("Open {monitor_name}"), "url": url}]);
        }
        if let Some(icon) = cfg_opt(config, "ntfyIcon") {
            data["icon"] = icon.into();
        }
        nu::send(req.json(&data)).await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;
    use ruptime_plugin::ruptime_core::MonitorTag;

    fn config(url: &str) -> JsonMap {
        cfg(
            json!({"ntfyserverurl": url, "ntfytopic": "alerts", "ntfyPriority": 3, "ntfyAuthenticationMethod": "accessToken",
            "ntfyaccesstoken": "tk", "ntfyCall": "yes"}),
        )
    }

    #[tokio::test]
    async fn test_message() {
        let m = mock(200, "{}").await;
        assert_eq!(
            Ntfy.send(&config(&m.url), &test_ctx())
                .await
                .ok()
                .as_deref(),
            Some("Sent Successfully.")
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/"));
        assert_eq!(r.header("authorization"), "Bearer tk");
        assert_eq!(r.header("x-call"), "yes");
        assert_eq!(
            r.json(),
            json!({"topic": "alerts", "title": "alerts [ruptime]", "message": "Test message", "priority": 3, "tags": ["test_tube"]})
        );
    }

    #[tokio::test]
    async fn down_and_up() {
        let m = mock(200, "{}").await;
        let mut down = down_ctx();
        if let Some(mon) = down.monitor.as_mut() {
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
        let mut c = config(&m.url);
        c.insert("ntfyAuthenticationMethod".into(), "usernamePassword".into());
        c.extend(cfg(
            json!({"ntfyusername": "u", "ntfypassword": "p", "ntfyIcon": "https://i.test/x.png"}),
        ));
        Ntfy.send(&c, &down).await.ok();
        Ntfy.send(&c, &up_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(r[0].header("authorization"), "Basic dTpw");
        assert_eq!(
            r[0].json(),
            json!({"topic": "alerts", "message": "beat msg", "priority": 4, "title": "My Site Down [ruptime]",
                "tags": ["red_circle", "env: prod", "web"],
                "actions": [{"action": "view", "label": "Open My Site", "url": "https://example.com"}],
                "icon": "https://i.test/x.png"})
        );
        assert_eq!(r[1].json()["priority"], 3);
        assert_eq!(r[1].json()["tags"], json!(["green_circle"]));
    }

    #[tokio::test]
    async fn templates() {
        let m = mock(200, "{}").await;
        let mut c = config(&m.url);
        c.extend(cfg(json!({"ntfyUseTemplate": true, "ntfyCustomTitle": "{{ name }} is {{ status }}", "ntfyCustomMessage": " "})));
        Ntfy.send(&c, &down_ctx()).await.ok();
        let b = m.one().json();
        assert_eq!(b["title"], "My Site is 🔴 Down");
        assert_eq!(b["message"], "beat msg");
    }
}
