//! Notification provider `gorush`. Upstream: server/notification-providers/gorush.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Gorush;

/// JavaScript `parseInt(v) || 0`.
fn parse_int(v: Option<&Value>) -> i64 {
    match v {
        Some(Value::Number(n)) => n.as_f64().map(|f| f.trunc() as i64).unwrap_or(0),
        Some(Value::String(s)) => {
            let s = s.trim_start();
            let (sign, digits) = match s.strip_prefix('-') {
                Some(rest) => (-1, rest),
                None => (1, s.strip_prefix('+').unwrap_or(s)),
            };
            let end = digits
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(digits.len());
            digits[..end].parse::<i64>().map(|n| sign * n).unwrap_or(0)
        }
        _ => 0,
    }
}

#[async_trait]
impl Notifier for Gorush {
    fn id(&self) -> &'static str {
        "gorush"
    }
    fn name(&self) -> &'static str {
        "Gorush"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("gorushDeviceToken", "Device Token").required(),
            Field::text("gorushServerURL", "Server URL").required(),
            Field::select(
                "gorushPlatform",
                "Platform",
                &[("ios", "iOS"), ("android", "Android"), ("huawei", "Huawei")],
            )
            .required(),
            Field::text("gorushTitle", "Title"),
            Field::select(
                "gorushPriority",
                "Priority",
                &[("normal", "Normal"), ("high", "High")],
            ),
            Field::number("gorushRetry", "Retry"),
            Field::text("gorushTopic", "Topic"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let platform = match cfg_str(config, "gorushPlatform").as_str() {
            "ios" => Some(1),
            "android" => Some(2),
            "huawei" => Some(3),
            _ => None,
        };
        let mut n = json!({
            "tokens": [config.get("gorushDeviceToken").cloned().unwrap_or(Value::Null)],
            "platform": platform,
            "message": ctx.msg,
            "title": config.get("gorushTitle"),
            "priority": config.get("gorushPriority"),
            "retry": parse_int(config.get("gorushRetry")),
            "topic": config.get("gorushTopic"),
        });
        // JSON.stringify drops undefined optionals
        if let Value::Object(o) = &mut n {
            o.retain(|k, v| {
                !(v.is_null() && ["platform", "title", "priority", "topic"].contains(&k.as_str()))
            });
        }
        let url = format!("{}/api/push", cfg_str(config, "gorushServerURL"));
        nu::post_json(&ctx.http, &url, &json!({"notifications": [n]})).await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    #[test]
    fn parse_int_like_js() {
        assert_eq!(parse_int(Some(&json!("3abc"))), 3);
        assert_eq!(parse_int(Some(&json!(""))), 0);
        assert_eq!(parse_int(Some(&json!(2.9))), 2);
        assert_eq!(parse_int(None), 0);
    }

    #[tokio::test]
    async fn sends_push() {
        let m = mock(200, "{}").await;
        let c = cfg(
            json!({"gorushServerURL": m.url, "gorushDeviceToken": "dev", "gorushPlatform": "android",
            "gorushTitle": "T", "gorushRetry": "2"}),
        );
        assert_eq!(
            Gorush.send(&c, &down_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        Gorush
            .send(
                &cfg(json!({"gorushServerURL": m.url, "gorushDeviceToken": "dev"})),
                &test_ctx(),
            )
            .await
            .ok();
        let r = m.requests();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/api/push"));
        assert_eq!(
            r[0].json(),
            json!({"notifications": [{"tokens": ["dev"], "platform": 2, "message": "[My Site] [🔴 Down] beat msg", "title": "T", "retry": 2}]})
        );
        assert_eq!(
            r[1].json(),
            json!({"notifications": [{"tokens": ["dev"], "message": "Test message", "retry": 0}]})
        );
    }
}
