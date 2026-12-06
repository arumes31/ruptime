//! Notification provider `Bark`. Upstream: server/notification-providers/bark.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_opt, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Bark;

/// A config string where only `null`/missing counts as unset (upstream `!= null` checks).
fn non_null(config: &JsonMap, key: &str) -> Option<String> {
    match config.get(key) {
        None | Some(Value::Null) => None,
        Some(_) => Some(cfg_str(config, key)),
    }
}

#[async_trait]
impl Notifier for Bark {
    fn id(&self) -> &'static str {
        "Bark"
    }
    fn name(&self) -> &'static str {
        "Bark"
    }
    fn fields(&self) -> Vec<Field> {
        let sounds = [
            "alarm",
            "anticipate",
            "bell",
            "birdsong",
            "bloom",
            "calypso",
            "chime",
            "choo",
            "descent",
            "electronic",
            "fanfare",
            "glass",
            "gotosleep",
            "healthnotification",
            "horn",
            "ladder",
            "mailsent",
            "minuet",
            "multiwayinvitation",
            "newmail",
            "newsflash",
            "noir",
            "paymentsuccess",
            "shake",
            "sherwoodforest",
            "silence",
            "spell",
            "suspense",
            "telegraph",
            "tiptoes",
            "typewriters",
            "update",
        ];
        let sound_opts: Vec<(&str, &str)> = sounds.iter().map(|s| (*s, *s)).collect();
        vec![
            Field::select(
                "apiVersion",
                "Bark API Version",
                &[("v1", "v1"), ("v2", "v2")],
            )
            .required(),
            Field::text("barkEndpoint", "Bark Endpoint").required(),
            Field::text("barkGroup", "Bark Group").required(),
            Field::select("barkSound", "Bark Sound", &sound_opts).required(),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let endpoint = cfg_str(config, "barkEndpoint");
        let endpoint = endpoint.strip_suffix('/').unwrap_or(&endpoint);
        let title = if nu::is_up(ctx) {
            "ruptime Monitor Up"
        } else if nu::is_down(ctx) {
            "ruptime Monitor Down"
        } else {
            "ruptime Message"
        };
        let req = match non_null(config, "apiVersion").as_deref() {
            None | Some("v1") => {
                let group = non_null(config, "barkGroup").unwrap_or_else(|| "ruptime".into());
                let sound = non_null(config, "barkSound").unwrap_or_else(|| "telegraph".into());
                let icon = nu::icon_url(ctx)
                    .map(|u| format!("icon={}&", nu::encode_uri_component(&u)))
                    .unwrap_or_default();
                let url = format!(
                    "{endpoint}/{}/{}?{icon}group={group}&sound={sound}",
                    nu::encode_uri_component(title),
                    nu::encode_uri_component(&ctx.msg)
                );
                ctx.http.get(url)
            }
            Some(_) => {
                let mut body = json!({
                    "title": title,
                    "body": ctx.msg,
                    "sound": cfg_opt(config, "barkSound").unwrap_or_else(|| "telegraph".into()),
                    "group": cfg_opt(config, "barkGroup").unwrap_or_else(|| "ruptime".into()),
                });
                if let Some(icon) = nu::icon_url(ctx) {
                    body["icon"] = icon.into();
                }
                ctx.http.post(endpoint).json(&body)
            }
        };
        let resp = nu::send(req).await?;
        Ok(format!(
            "Bark notification succeed: {}",
            resp.status().canonical_reason().unwrap_or("")
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[tokio::test]
    async fn v1_get() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"barkEndpoint": format!("{}/key/", m.url), "barkGroup": "G", "barkSound": "bell"}),
        );
        assert_eq!(
            Bark.send(&c, &down_ctx()).await.ok().as_deref(),
            Some("Bark notification succeed: OK")
        );
        let r = m.one();
        assert_eq!(r.method, "GET");
        assert_eq!(
            r.path(),
            "/key/ruptime%20Monitor%20Down/%5BMy%20Site%5D%20%5B%F0%9F%94%B4%20Down%5D%20beat%20msg"
        );
        assert_eq!(
            r.query(),
            vec![
                ("group".into(), "G".into()),
                ("sound".into(), "bell".into())
            ]
        );
    }

    #[tokio::test]
    async fn v2_post() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"apiVersion": "v2", "barkEndpoint": format!("{}/push", m.url)}));
        Bark.send(&c, &test_ctx()).await.ok();
        Bark.send(&c, &up_ctx()).await.ok();
        let r = m.requests();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/push"));
        assert_eq!(
            r[0].json(),
            json!({"title": "ruptime Message", "body": "Test message", "sound": "telegraph", "group": "ruptime"})
        );
        assert_eq!(r[1].json()["title"], "ruptime Monitor Up");
    }
}
