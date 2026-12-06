//! Notification provider `Indigo`. Upstream: server/notification-providers/indigo.js
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{self as nu, cfg_str};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Indigo;

/// JS `parseInt`: leading integer of the string, 0 (falsy) when there is none.
fn parse_int(s: &str) -> i64 {
    let s = s.trim();
    let (neg, digits) = match s.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, s.strip_prefix('+').unwrap_or(s)),
    };
    let end = digits
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(digits.len());
    let n: i64 = digits[..end].parse().unwrap_or(0);
    if neg { -n } else { n }
}

#[async_trait]
impl Notifier for Indigo {
    fn id(&self) -> &'static str {
        "Indigo"
    }
    fn name(&self) -> &'static str {
        "Indigo"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::url("indigoUrl", "Indigo URL")
                .required()
                .placeholder("https://your-reflector.indigodomo.net"),
            Field::bool("indigoIgnoreTlsError", "Ignore TLS Error"),
            Field::password("indigoApiKey", "API Key").required(),
            Field::number("indigoVariableId", "Variable ID"),
            Field::number("indigoActionGroupId", "Action Group ID"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let base = cfg_str(config, "indigoUrl");
        let url = format!("{}/v2/api/command", base.trim().trim_end_matches('/'));
        let variable_id = parse_int(&cfg_str(config, "indigoVariableId"));
        let action_group_id = parse_int(&cfg_str(config, "indigoActionGroupId"));
        if variable_id == 0 && action_group_id == 0 {
            anyhow::bail!("Set an Indigo variable ID, an action group ID, or both.");
        }
        // The variable is written first so the action group can read it.
        let mut commands = vec![];
        if variable_id != 0 {
            commands.push(json!({"id": "ruptime", "message": "indigo.variable.updateValue", "objectId": variable_id, "parameters": {"value": ctx.msg}}));
        }
        if action_group_id != 0 {
            commands.push(json!({"id": "ruptime", "message": "indigo.actionGroup.execute", "objectId": action_group_id}));
        }
        // The Indigo Web Server on a LAN uses a self-signed certificate.
        let http = if nu::cfg_bool(config, "indigoIgnoreTlsError") {
            nu::insecure_client()?
        } else {
            ctx.http.clone()
        };
        let auth = format!("Bearer {}", cfg_str(config, "indigoApiKey"));
        for command in commands {
            let resp = nu::send(
                http.post(&url)
                    .header("Authorization", &auth)
                    .json(&command),
            )
            .await?;
            let data = nu::json_body(resp).await?;
            let truthy =
                |v: &Value| !matches!(v, Value::Null | Value::Bool(false)) && v != "" && v != 0;
            if truthy(&data["error"]) || truthy(&data["validationErrors"]) {
                let detail = match &data["error"] {
                    Value::String(s) if !s.is_empty() => s.clone(),
                    e if truthy(e) => e.to_string(),
                    _ => data["validationErrors"].to_string(),
                };
                anyhow::bail!(
                    "Indigo rejected {}: {detail}",
                    command["message"].as_str().unwrap_or_default()
                );
            }
        }
        Ok(nu::SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::*;

    fn config(url: &str, extra: Value) -> JsonMap {
        let mut c = cfg(json!({"indigoUrl": format!("{url}/"), "indigoApiKey": "key"}));
        c.extend(cfg(extra));
        c
    }

    // Port of upstream test-indigo.js
    #[tokio::test]
    async fn writes_variable_then_executes_action_group() {
        let m = mock(200, r#"{"success":true}"#).await;
        let ctx = NotifyContext {
            msg: "[MQTT] [🔴 Down] timeout".into(),
            ..test_ctx()
        };
        let r = Indigo
            .send(
                &config(
                    &m.url,
                    json!({"indigoVariableId": "111", "indigoActionGroupId": "222"}),
                ),
                &ctx,
            )
            .await;
        assert_eq!(r.ok().as_deref(), Some("Sent Successfully."));
        let reqs = m.requests();
        assert_eq!(
            reqs.iter().map(|r| r.path()).collect::<Vec<_>>(),
            ["/v2/api/command", "/v2/api/command"]
        );
        assert_eq!(
            reqs.iter().map(|r| r.json()).collect::<Vec<_>>(),
            vec![
                json!({"id": "ruptime", "message": "indigo.variable.updateValue", "objectId": 111, "parameters": {"value": "[MQTT] [🔴 Down] timeout"}}),
                json!({"id": "ruptime", "message": "indigo.actionGroup.execute", "objectId": 222}),
            ]
        );
        assert_eq!(reqs[0].header("authorization"), "Bearer key");
    }

    #[tokio::test]
    async fn requires_variable_or_action_group() {
        let e = Indigo
            .send(&config("http://127.0.0.1:1", json!({})), &test_ctx())
            .await
            .err()
            .map(|e| e.to_string());
        assert!(
            e.unwrap_or_default()
                .contains("variable ID, an action group ID")
        );
    }

    #[tokio::test]
    async fn reports_http_400_validation_errors() {
        let body = r#"{"id":"ruptime","validationErrors":{"objectId":"id is not a valid Indigo Action Group"},"error":"invalid command payload received, id: 'ruptime'"}"#;
        let m = mock(400, body).await;
        let e = Indigo
            .send(
                &config(&m.url, json!({"indigoActionGroupId": "1"})),
                &test_ctx(),
            )
            .await
            .err()
            .map(|e| e.to_string());
        assert!(
            e.unwrap_or_default()
                .contains("not a valid Indigo Action Group")
        );
    }

    #[tokio::test]
    async fn reports_errors_in_response_body() {
        let m = mock(200, r#"{"error":"object not found","id":"ruptime"}"#).await;
        let e = Indigo
            .send(
                &config(&m.url, json!({"indigoActionGroupId": "999"})),
                &test_ctx(),
            )
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            e.as_deref(),
            Some("Indigo rejected indigo.actionGroup.execute: object not found")
        );
    }

    #[test]
    fn parse_int_like_js() {
        assert_eq!(
            (
                parse_int("12ab"),
                parse_int(""),
                parse_int("x"),
                parse_int(" -3")
            ),
            (12, 0, 0, -3)
        );
    }
    #[tokio::test]
    async fn ignore_tls_error_still_sends() {
        let m = mock(200, r#"{"success":true}"#).await;
        let c = config(
            &m.url,
            json!({"indigoActionGroupId": "1", "indigoIgnoreTlsError": true}),
        );
        let r = Indigo.send(&c, &test_ctx()).await;
        assert_eq!(r.ok().as_deref(), Some("Sent Successfully."));
        assert_eq!(m.one().header("authorization"), "Bearer key");
    }
}
