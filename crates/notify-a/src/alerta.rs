//! Notification provider `alerta`. Upstream: server/notification-providers/alerta.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Alerta;

#[async_trait]
impl Notifier for Alerta {
    fn id(&self) -> &'static str {
        "alerta"
    }
    fn name(&self) -> &'static str {
        "Alerta"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("alertaApiEndpoint", "API Endpoint").required(),
            Field::text("alertaEnvironment", "Environment").required(),
            Field::text("alertaApiKey", "API Key").required(),
            Field::text("alertaAlertState", "Alert State")
                .required()
                .placeholder("critical"),
            Field::text("alertaRecoverState", "Recover State")
                .required()
                .placeholder("cleared"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let data = json!({
            "environment": cfg_str(config, "alertaEnvironment"),
            "severity": "critical",
            "correlate": [],
            "service": ["ruptime"],
            "value": "Timeout",
            "tags": ["ruptime"],
            "attributes": {},
            "origin": "ruptime",
            "type": "exceptionAlert",
        });
        let monitor = ctx.monitor.as_ref().filter(|_| ctx.heartbeat.is_some());
        let mut body = match monitor {
            Some(m) => json!({
                "correlate": ["service_up", "service_down"],
                "event": m.kind,
                "group": format!("ruptime-{}", m.kind),
                "resource": m.name,
            }),
            None => {
                json!({"event": "msg", "text": ctx.msg, "group": "ruptime-msg", "resource": "Message"})
            }
        };
        // Object.assign(target, data): `data` keys win, as upstream
        if let (Value::Object(b), Value::Object(d)) = (&mut body, data) {
            b.extend(d);
            if let Some(m) = monitor {
                let (state_key, word) = if nu::is_down(ctx) {
                    ("alertaAlertState", "down")
                } else if nu::is_up(ctx) {
                    ("alertaRecoverState", "up")
                } else {
                    return Ok(nu::SENT.into());
                };
                b.insert(
                    "severity".into(),
                    config.get(state_key).cloned().unwrap_or(Value::Null),
                );
                b.insert(
                    "text".into(),
                    format!("Service {} is {word}.", m.kind).into(),
                );
            }
        }
        let req = ctx
            .http
            .post(cfg_str(config, "alertaApiEndpoint"))
            .header("Content-Type", "application/json;charset=UTF-8")
            .header(
                "Authorization",
                format!("Key {}", cfg_str(config, "alertaApiKey")),
            )
            .body(body.to_string());
        nu::send(req).await?;
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    fn config(url: &str) -> JsonMap {
        cfg(
            json!({"alertaApiEndpoint": format!("{url}/api/alert"), "alertaEnvironment": "Production",
            "alertaApiKey": "k", "alertaAlertState": "critical", "alertaRecoverState": "cleared"}),
        )
    }

    #[tokio::test]
    async fn test_message() {
        let m = mock(200, "{}").await;
        let r = Alerta.send(&config(&m.url), &test_ctx()).await;
        assert_eq!(r.ok().as_deref(), Some("Sent Successfully."));
        let req = m.one();
        assert_eq!((req.method.as_str(), req.path()), ("POST", "/api/alert"));
        assert_eq!(req.header("authorization"), "Key k");
        assert_eq!(req.header("content-type"), "application/json;charset=UTF-8");
        let b = req.json();
        assert_eq!(
            (
                b["event"].as_str(),
                b["text"].as_str(),
                b["resource"].as_str()
            ),
            (Some("msg"), Some("Test message"), Some("Message"))
        );
        assert_eq!(b["environment"], "Production");
        assert_eq!(b["correlate"], json!([]));
    }

    #[tokio::test]
    async fn down_and_up() {
        let m = mock(200, "{}").await;
        Alerta.send(&config(&m.url), &down_ctx()).await.ok();
        Alerta.send(&config(&m.url), &up_ctx()).await.ok();
        let r = m.requests();
        assert_eq!(r[0].json()["severity"], "critical");
        assert_eq!(r[0].json()["text"], "Service http is down.");
        assert_eq!(r[0].json()["resource"], "My Site");
        // data.correlate overrides the up/down correlate, as Object.assign does upstream
        assert_eq!(r[0].json()["correlate"], json!([]));
        assert_eq!(r[1].json()["severity"], "cleared");
        assert_eq!(r[1].json()["text"], "Service http is up.");
    }

    #[tokio::test]
    async fn http_error_is_reported() {
        let m = mock(500, r#"{"status":"error"}"#).await;
        let e = Alerta
            .send(&config(&m.url), &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some(
                r#"Request failed with status code 500 (code=ERR_BAD_RESPONSE) (HTTP 500 Internal Server Error) {"status":"error"}"#
            )
        );
    }
}
