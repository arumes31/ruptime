//! Notification provider `DingDing`. Upstream: server/notification-providers/dingding.js
use base64::Engine as _;
use hmac::{KeyInit, Mac};
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap, Status};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

use ruptime_plugin::notify_util::encode_uri_component;

pub struct Dingding;

fn sign(timestamp: i64, secret: &str) -> anyhow::Result<String> {
    let mut mac = hmac::Hmac::<sha2::Sha256>::new_from_slice(secret.as_bytes())?;
    mac.update(format!("{timestamp}\n{secret}").as_bytes());
    Ok(base64::engine::general_purpose::STANDARD.encode(mac.finalize().into_bytes()))
}

fn status_to_string(s: Status) -> String {
    match s {
        Status::Down => "DOWN".into(),
        Status::Up => "UP".into(),
        other => i16::from(other).to_string(),
    }
}

fn list(config: &JsonMap, key: &str) -> Vec<Value> {
    config
        .get(key)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default()
}

#[async_trait]
impl Notifier for Dingding {
    fn id(&self) -> &'static str {
        "DingDing"
    }
    fn name(&self) -> &'static str {
        "DingDing (钉钉自定义机器人)"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("webHookUrl", "WebHookUrl").required(),
            Field::password("secretKey", "SecretKey").required().help(
                "For safety, must use secret key. Read more: https://developers.dingtalk.com/document/robots/custom-robot-access",
            ),
            Field::select(
                "mentioning",
                "Mentioning",
                &[
                    ("nobody", "Don't mention people"),
                    ("everyone", "Mention @everyone"),
                    ("specify-mobiles", "Mention mobile list"),
                    ("specify-users", "Mention user id list"),
                ],
            )
            .required()
            .default_value("nobody"),
            Field::json("mobileList", "Mobile list")
                .required()
                .placeholder("Enter a list of mobile")
                .default_value(json!([]))
                .show_when("mentioning", &["specify-mobiles"]),
            Field::json("userList", "User ID list")
                .required()
                .placeholder("Enter a list of userId")
                .default_value(json!([]))
                .show_when("mentioning", &["specify-users"]),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let mentioning = cfg_str(config, "mentioning");
        let mobiles = if mentioning == "specify-mobiles" {
            list(config, "mobileList")
        } else {
            vec![]
        };
        let users = if mentioning == "specify-users" {
            list(config, "userList")
        } else {
            vec![]
        };
        // DingTalk only notifies members whose @id is in the text; upstream means "\n@a @b"
        // (an operator-precedence bug there drops the ids).
        let ids: Vec<String> = mobiles
            .iter()
            .chain(&users)
            .map(|v| {
                format!(
                    "@{}",
                    v.as_str().map_or_else(|| v.to_string(), str::to_string)
                )
            })
            .collect();
        let mention = if ids.is_empty() {
            String::new()
        } else {
            format!("\n{}", ids.join(" "))
        };
        let at =
            json!({"isAtAll": mentioning == "everyone", "atUserIds": users, "atMobiles": mobiles});
        let params = match (&ctx.heartbeat, &ctx.monitor) {
            (Some(h), m) => {
                let hb = nu::heartbeat_json(h, ctx);
                let name = m.as_ref().map(|m| m.name.as_str()).unwrap_or_default();
                let st = status_to_string(h.status);
                json!({
                    "msgtype": "markdown",
                    "markdown": {
                        "title": format!("[{st}] {name}"),
                        "text": format!("## [{st}] {name} \n> {}\n> Time ({}): {}{mention}",
                            hb["msg"].as_str().unwrap_or_default(), hb["timezone"].as_str().unwrap_or_default(),
                            hb["localDateTime"].as_str().unwrap_or_default()),
                    },
                    "at": at,
                })
            }
            (None, _) => {
                json!({"msgtype": "text", "text": {"content": format!("{}{mention}", ctx.msg)}, "at": at})
            }
        };
        let timestamp = chrono::Utc::now().timestamp_millis();
        let url = format!(
            "{}&timestamp={timestamp}&sign={}",
            cfg_str(config, "webHookUrl"),
            encode_uri_component(&sign(timestamp, &cfg_str(config, "secretKey"))?)
        );
        let resp = nu::send(
            ctx.http
                .post(url)
                .header("Content-Type", "application/json")
                .body(params.to_string()),
        )
        .await?;
        let data = nu::json_body(resp).await?;
        match data["errmsg"].as_str() {
            Some("ok") => Ok(nu::SENT.into()),
            other => anyhow::bail!("{}", other.unwrap_or("undefined")),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    fn check_sign(r: &Captured) {
        let q = r.query();
        let get = |k: &str| {
            q.iter()
                .find(|(a, _)| a == k)
                .map(|(_, v)| v.clone())
                .unwrap_or_default()
        };
        let ts: i64 = get("timestamp").parse().unwrap_or_default();
        assert_eq!(get("sign"), sign(ts, "sec").unwrap_or_default());
        assert_eq!(get("access_token"), "x");
    }

    #[tokio::test]
    async fn text_and_markdown() {
        let m = mock(200, r#"{"errcode":0,"errmsg":"ok"}"#).await;
        let c = cfg(
            json!({"webHookUrl": format!("{}/robot/send?access_token=x", m.url), "secretKey": "sec",
            "mentioning": "specify-mobiles", "mobileList": ["138"]}),
        );
        assert_eq!(
            Dingding.send(&c, &test_ctx()).await.ok().as_deref(),
            Some("Sent Successfully.")
        );
        Dingding.send(&c, &down_ctx()).await.ok();
        let r = m.requests();
        assert_eq!((r[0].method.as_str(), r[0].path()), ("POST", "/robot/send"));
        assert_eq!(r[0].header("content-type"), "application/json");
        check_sign(&r[0]);
        assert_eq!(
            r[0].json(),
            json!({"msgtype": "text", "text": {"content": "Test message\n@138"}, "at": {"isAtAll": false, "atUserIds": [], "atMobiles": ["138"]}})
        );
        assert_eq!(r[1].json()["markdown"]["title"], "[DOWN] My Site");
        assert_eq!(
            r[1].json()["markdown"]["text"],
            "## [DOWN] My Site \n> beat msg\n> Time (UTC): 2023-11-14 22:13:20\n@138"
        );
    }

    #[tokio::test]
    async fn errmsg_is_error() {
        let m = mock(200, r#"{"errcode":310000,"errmsg":"sign not match"}"#).await;
        let c = cfg(
            json!({"webHookUrl": format!("{}/robot/send?access_token=x", m.url), "secretKey": "sec"}),
        );
        assert_eq!(
            Dingding
                .send(&c, &up_ctx())
                .await
                .err()
                .map(|e| e.to_string())
                .as_deref(),
            Some("sign not match")
        );
    }
}
