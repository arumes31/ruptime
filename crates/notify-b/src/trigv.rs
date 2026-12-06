//! Notification provider `trigv`. Upstream: server/notification-providers/trigv.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{SENT, axios_error, cfg_opt, cfg_str, http_status_error, status};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use crate::util::{api, local_time};

pub struct Trigv;

/// Event payload (upstream body construction).
fn payload(config: &JsonMap, ctx: &NotifyContext) -> Value {
    let mut title = ctx
        .monitor
        .as_ref()
        .map(|m| m.name.clone())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| "ruptime".into());
    let mut description = ctx.msg.clone();
    let mut level = "info";
    if let Some(hb) = &ctx.heartbeat {
        match status(ctx) {
            Some(Status::Down) => {
                title.push_str(" is down");
                level = "error";
            }
            Some(Status::Up) => {
                title.push_str(" is up");
                level = "success";
            }
            _ => {}
        }
        let (tz, local) = local_time(ctx).unwrap_or_default();
        let msg = if hb.msg.is_empty() { "N/A" } else { &hb.msg };
        description = format!("{msg}\nTime ({tz}): {local}");
    }
    let mut data = json!({
        "channel": cfg_opt(config, "trigvChannel").unwrap_or_else(|| "general".into()),
        "title": title.chars().take(255).collect::<String>(),
        "description": description.chars().take(1000).collect::<String>(),
        "level": level,
    });
    if let Some(u) = ctx.monitor.as_ref().and_then(|m| m.url.as_deref())
        && !u.is_empty()
        && u.len() <= 2048
        && url::Url::parse(u).is_ok_and(|p| p.scheme() == "http" || p.scheme() == "https")
    {
        data["url"] = json!(u);
    }
    data
}

#[async_trait]
impl Notifier for Trigv {
    fn id(&self) -> &'static str {
        "trigv"
    }
    fn name(&self) -> &'static str {
        "Trigv"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::password("trigvApiKey", "API Key").required(),
            Field::text("trigvChannel", "Channel")
                .placeholder("general")
                .help(
                    "Enter your channel slug (up to 120 characters). Leave empty to use general.",
                ),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let resp = ctx
            .http
            .post(api("https://api.trigv.com/v1/events"))
            .header(
                "Authorization",
                format!("Bearer {}", cfg_str(config, "trigvApiKey")),
            )
            .header("Accept", "application/json")
            .json(&payload(config, ctx))
            .send()
            .await
            .map_err(|e| axios_error(&e))?;
        // upstream validateStatus: only 202 counts as success
        if resp.status().as_u16() != 202 {
            let st = resp.status();
            let body = resp.text().await.unwrap_or_default();
            return Err(http_status_error(st, &body));
        }
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;
    use ruptime_plugin::ruptime_core::Monitor;

    fn conf() -> JsonMap {
        cfg(
            json!({"trigvApiKey": format!("trgv_Ab123456_{}", "a".repeat(32)), "trigvChannel": "monitoring"}),
        )
    }

    fn with_monitor(name: &str, url: Option<&str>, msg: &str) -> NotifyContext {
        let mut c = ctx_test();
        c.msg = msg.into();
        c.monitor = Some(Monitor {
            name: name.into(),
            url: url.map(Into::into),
            ..Default::default()
        });
        c
    }

    #[tokio::test]
    async fn down_alert_endpoint_headers_body() {
        let m = mock(202, "").await;
        let mut c = ctx_down();
        if let Some(mon) = c.monitor.as_mut() {
            mon.url = Some("https://example.com/status".into());
        }
        assert_eq!(Trigv.send(&conf(), &c).await.ok().as_deref(), Some(SENT));
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/v1/events"));
        assert_eq!(
            r.header("authorization"),
            format!("Bearer trgv_Ab123456_{}", "a".repeat(32))
        );
        assert_eq!(r.header("content-type"), "application/json");
        assert_eq!(r.header("accept"), "application/json");
        assert_eq!(
            r.json(),
            json!({"channel": "monitoring", "title": "My Site is down",
                "description": "connection refused\nTime (UTC): 2026-01-02 03:04:05", "level": "error",
                "url": "https://example.com/status"})
        );
    }

    #[tokio::test]
    async fn up_alert() {
        let m = mock(202, "").await;
        Trigv.send(&conf(), &ctx_up()).await.ok();
        let j = m.one().json();
        assert_eq!(j["title"], "My Site is up");
        assert_eq!(
            j["description"],
            "200 - OK\nTime (UTC): 2026-01-02 03:04:05"
        );
        assert_eq!(j["level"], "success");
    }

    #[tokio::test]
    async fn test_notification() {
        let m = mock(202, "").await;
        let mut c = ctx_test();
        c.msg = "Test notification".into();
        Trigv.send(&conf(), &c).await.ok();
        assert_eq!(
            m.one().json(),
            json!({"channel": "monitoring", "title": "ruptime", "description": "Test notification", "level": "info"})
        );
    }

    #[tokio::test]
    async fn info_alert_for_expiry_messages() {
        let m = mock(202, "").await;
        Trigv
            .send(
                &conf(),
                &with_monitor(
                    "Website",
                    Some("https://example.com/status"),
                    "Certificate expires soon",
                ),
            )
            .await
            .ok();
        assert_eq!(
            m.one().json(),
            json!({"channel": "monitoring", "title": "Website", "description": "Certificate expires soon",
                "level": "info", "url": "https://example.com/status"})
        );
    }

    #[tokio::test]
    async fn default_channel() {
        let m = mock(202, "").await;
        Trigv
            .send(&cfg(json!({"trigvApiKey": "k"})), &ctx_test())
            .await
            .ok();
        Trigv
            .send(
                &cfg(json!({"trigvApiKey": "k", "trigvChannel": ""})),
                &ctx_test(),
            )
            .await
            .ok();
        assert!(m.reqs().iter().all(|r| r.json()["channel"] == "general"));
    }

    #[tokio::test]
    async fn truncates() {
        let m = mock(202, "").await;
        let (name, message) = ("n".repeat(256), "m".repeat(1001));
        Trigv
            .send(&conf(), &with_monitor(&name, None, &message))
            .await
            .ok();
        let mut c = with_monitor(&name, None, &message);
        c.heartbeat = Some(heartbeat(Status::Pending));
        if let Some(h) = c.heartbeat.as_mut() {
            h.msg = message.clone();
        }
        Trigv.send(&conf(), &c).await.ok();
        for r in m.reqs() {
            assert_eq!(r.json()["title"], "n".repeat(255));
            assert_eq!(r.json()["description"], "m".repeat(1000));
        }
    }

    #[tokio::test]
    async fn only_usable_urls() {
        let m = mock(202, "").await;
        let long = format!("https://example.com/{}", "a".repeat(2048));
        let urls = [
            Some("http://example.com/"),
            Some("https://example.com/"),
            None,
            Some(""),
            Some("https://"),
            Some("example.com"),
            Some("127.0.0.1:3000"),
            Some("ftp://example.com/"),
            Some("docker://container"),
            Some(long.as_str()),
        ];
        for u in urls {
            Trigv
                .send(&conf(), &with_monitor("Monitor", u, "Test"))
                .await
                .ok();
        }
        for (i, r) in m.reqs().iter().enumerate() {
            let j = r.json();
            if i < 2 {
                assert_eq!(j["url"], json!(urls[i]));
            } else {
                assert!(j.get("url").is_none(), "{i}: {j}");
            }
        }
    }

    #[tokio::test]
    async fn api_errors_and_non_202() {
        let _m = mock(401, r#"{"message":"Invalid API key"}"#).await;
        let e = Trigv
            .send(&conf(), &ctx_test())
            .await
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(
            e.contains("HTTP 401") && e.contains("Invalid API key"),
            "{e}"
        );
        let _m = mock(200, "{}").await;
        assert!(Trigv.send(&conf(), &ctx_test()).await.is_err());
    }
}
