//! Notification provider `lunasea`. Upstream: server/notification-providers/lunasea.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::json;

const BASE: &str = "https://notify.lunasea.app";

pub struct Lunasea;

fn target(config: &JsonMap) -> String {
    if cfg_str(config, "lunaseaTarget") == "user" {
        format!("user/{}", cfg_str(config, "lunaseaUserID"))
    } else {
        format!("device/{}", cfg_str(config, "lunaseaDevice"))
    }
}

async fn send_to(base: &str, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
    let body = match &ctx.heartbeat {
        None => json!({"title": "ruptime Alert", "body": ctx.msg}),
        Some(h) => {
            let label = match h.status {
                Status::Down => "[🔴 Down]",
                Status::Up => "[✅ Up]",
                // upstream returns undefined (no request) for other statuses
                _ => return Ok(String::new()),
            };
            let hb = nu::heartbeat_json(h, ctx);
            let name = ctx
                .monitor
                .as_ref()
                .map(|m| m.name.as_str())
                .unwrap_or_default();
            json!({
                "title": format!("ruptime Alert: {name}"),
                "body": format!("{label} {}\nTime ({}): {}", hb["msg"].as_str().unwrap_or_default(),
                    hb["timezone"].as_str().unwrap_or_default(), hb["localDateTime"].as_str().unwrap_or_default()),
            })
        }
    };
    nu::post_json(
        &ctx.http,
        &format!("{base}/v1/custom/{}", target(config)),
        &body,
    )
    .await?;
    Ok(nu::SENT.into())
}

#[async_trait]
impl Notifier for Lunasea {
    fn id(&self) -> &'static str {
        "lunasea"
    }
    fn name(&self) -> &'static str {
        "LunaSea"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::select(
                "lunaseaTarget",
                "Target",
                &[("device", "Device ID"), ("user", "User ID")],
            )
            .required()
            .default_value("device"),
            Field::text("lunaseaDevice", "Device ID").show_when("lunaseaTarget", &["device", ""]),
            Field::text("lunaseaUserID", "User ID").show_when("lunaseaTarget", &["user"]),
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
    async fn test_down_up() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"lunaseaTarget": "device", "lunaseaDevice": "dev1"}));
        for ctx in [test_ctx(), down_ctx(), up_ctx()] {
            assert_eq!(
                send_to(&m.url, &c, &ctx).await.ok().as_deref(),
                Some("Sent Successfully.")
            );
        }
        let r = m.requests();
        assert_eq!(
            (r[0].method.as_str(), r[0].path()),
            ("POST", "/v1/custom/device/dev1")
        );
        assert_eq!(
            r[0].json(),
            json!({"title": "ruptime Alert", "body": "Test message"})
        );
        assert_eq!(
            r[1].json(),
            json!({"title": "ruptime Alert: My Site", "body": "[🔴 Down] beat msg\nTime (UTC): 2023-11-14 22:13:20"})
        );
        assert!(
            r[2].json()["body"]
                .as_str()
                .unwrap_or_default()
                .starts_with("[✅ Up] beat msg")
        );
    }

    #[tokio::test]
    async fn user_target() {
        let m = mock(200, "{}").await;
        send_to(
            &m.url,
            &cfg(json!({"lunaseaTarget": "user", "lunaseaUserID": "u9"})),
            &test_ctx(),
        )
        .await
        .ok();
        assert_eq!(m.one().path(), "/v1/custom/user/u9");
    }
}
