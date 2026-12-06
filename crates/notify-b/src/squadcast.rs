//! Notification provider `squadcast`. Upstream: server/notification-providers/squadcast.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{
    SENT, cfg_str, ctx_heartbeat_json, extract_address, is_down, post_json,
};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Squadcast;

#[async_trait]
impl Notifier for Squadcast {
    fn id(&self) -> &'static str {
        "squadcast"
    }
    fn name(&self) -> &'static str {
        "SquadCast"
    }
    fn fields(&self) -> Vec<Field> {
        vec![Field::text("squadcastWebhookURL", "Post URL").required()]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let heartbeat = ctx_heartbeat_json(ctx);
        let mut data = JsonMap::new();
        data.insert("message".into(), json!(ctx.msg));
        data.insert("description".into(), json!(""));
        data.insert("tags".into(), json!({}));
        data.insert("heartbeat".into(), heartbeat.clone());
        data.insert("source".into(), json!("ruptime"));
        if let (Some(m), false) = (&ctx.monitor, heartbeat.is_null()) {
            data.insert("description".into(), heartbeat["msg"].clone());
            data.insert("event_id".into(), heartbeat["monitorID"].clone());
            let (message, status) = if is_down(ctx) {
                (format!("{} is DOWN", m.name), "trigger")
            } else {
                (format!("{} is UP", m.name), "resolve")
            };
            data.insert("message".into(), json!(message));
            data.insert("status".into(), json!(status));
            let mut tags = JsonMap::new();
            tags.insert("AlertAddress".into(), json!(extract_address(Some(m))));
            for t in &m.tags {
                let mut tag = json!({"value": t.value});
                // a tag without colour (null upstream) carries no `color`
                if !t.color.is_empty() {
                    tag["color"] = json!(t.color);
                }
                tags.insert(t.name.clone(), tag);
            }
            data.insert("tags".into(), Value::Object(tags));
        }
        post_json(
            &ctx.http,
            &cfg_str(config, "squadcastWebhookURL"),
            &Value::Object(data),
        )
        .await?;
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
        let m = mock(200, "{}").await;
        let c = cfg(json!({"squadcastWebhookURL": format!("{}/sq", m.url)}));
        assert_eq!(
            Squadcast.send(&c, &ctx_test()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/sq"));
        assert_eq!(
            r.json(),
            json!({"message": "ruptime Testing", "description": "", "tags": {}, "heartbeat": null, "source": "ruptime"})
        );
    }

    #[tokio::test]
    async fn down_and_up() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"squadcastWebhookURL": format!("{}/sq", m.url)}));
        let mut ctx = ctx_down();
        if let Some(mon) = ctx.monitor.as_mut() {
            mon.tags = vec![MonitorTag {
                name: "env".into(),
                value: "prod".into(),
                color: "#fff".into(),
                ..Default::default()
            }];
        }
        Squadcast.send(&c, &ctx).await.ok();
        Squadcast.send(&c, &ctx_up()).await.ok();
        let r = m.reqs();
        let d = r[0].json();
        assert_eq!(d["message"], "My Site is DOWN");
        assert_eq!(d["status"], "trigger");
        assert_eq!(d["description"], "connection refused");
        assert_eq!(d["event_id"], 7);
        assert_eq!(
            d["tags"],
            json!({"AlertAddress": "https://example.com", "env": {"value": "prod", "color": "#fff"}})
        );
        let u = r[1].json();
        assert_eq!(
            (u["message"].as_str(), u["status"].as_str()),
            (Some("My Site is UP"), Some("resolve"))
        );
    }
    #[tokio::test]
    async fn tag_without_color_has_no_color_key() {
        let m = mock(200, "{}").await;
        let c = cfg(json!({"squadcastWebhookURL": m.url}));
        let mut ctx = ctx_down();
        if let Some(mon) = ctx.monitor.as_mut() {
            mon.tags = vec![MonitorTag {
                name: "env".into(),
                value: "prod".into(),
                ..Default::default()
            }];
        }
        Squadcast.send(&c, &ctx).await.ok();
        assert_eq!(m.one().json()["tags"]["env"], json!({"value": "prod"}));
    }
}
