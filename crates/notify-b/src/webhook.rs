//! Notification provider `webhook`. Upstream: server/notification-providers/webhook.js
use reqwest::header::{HeaderMap, HeaderName, HeaderValue};
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::notify_util::{
    SENT, cfg_opt, cfg_str, ctx_heartbeat_json, ctx_monitor_json, render_template, send,
};
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{Notifier, NotifyContext};
use serde_json::{Value, json};

pub struct Webhook;

/// Parse a JSON object of extra headers (upstream error text on failure). Applied with
/// `RequestBuilder::headers`, which replaces same-named headers like axios' header merge.
pub(crate) fn additional_headers(raw: &str, what: &str) -> anyhow::Result<HeaderMap> {
    let Ok(Value::Object(map)) = serde_json::from_str::<Value>(raw) else {
        anyhow::bail!("{what} is not a valid JSON");
    };
    let mut out = HeaderMap::new();
    for (k, v) in map {
        let v = match v {
            Value::String(s) => s,
            v => v.to_string(),
        };
        out.insert(
            HeaderName::from_bytes(k.as_bytes())?,
            HeaderValue::from_str(&v)?,
        );
    }
    Ok(out)
}

#[async_trait]
impl Notifier for Webhook {
    fn id(&self) -> &'static str {
        "webhook"
    }
    fn name(&self) -> &'static str {
        "Webhook"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::url("webhookURL", "Post URL").required(),
            Field::select("httpMethod", "HTTP Method", &[("post", "POST"), ("get", "GET")]).default_value("post"),
            Field::select(
                "webhookContentType",
                "Request Body",
                &[
                    ("json", "Preset - application/json"),
                    ("form-data", "Preset - multipart/form-data"),
                    ("custom", "Custom Body"),
                ],
            )
            .required()
            .show_when("httpMethod", &["post", ""]),
            // shortcut: still shown for GET with a stale "custom" content type (one condition key only)
            Field::textarea("webhookCustomBody", "Custom Body")
                .required()
                .placeholder(
                    "{\n    \"Title\": \"ruptime Alert{% if monitorJSON %} - {{ monitorJSON['name'] }}{% endif %}\",\n    \"Body\": \"{{ msg }}\"\n}",
                )
                .show_when("webhookContentType", &["custom"]),
            Field::json("webhookAdditionalHeaders", "Additional Headers")
                .help("Sets additional headers sent with the webhook. Each header should be defined as a JSON key/value.")
                .placeholder("{\n    \"Authorization\": \"Authorization Token\"\n}"),
        ]
    }
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String> {
        let url = cfg_str(config, "webhookURL");
        let method = cfg_opt(config, "httpMethod")
            .map(|m| m.to_lowercase())
            .unwrap_or_else(|| "post".into());
        let (monitor, heartbeat) = (ctx_monitor_json(ctx), ctx_heartbeat_json(ctx));
        let data = json!({"heartbeat": heartbeat, "monitor": monitor, "msg": ctx.msg});
        let headers = match cfg_opt(config, "webhookAdditionalHeaders") {
            Some(raw) => additional_headers(&raw, "Additional Headers")?,
            None => HeaderMap::new(),
        };

        let req = if method == "get" {
            let mut params = vec![("msg", ctx.msg.clone())];
            if !heartbeat.is_null() {
                params.push(("heartbeat", heartbeat.to_string()));
            }
            if !monitor.is_null() {
                params.push(("monitor", monitor.to_string()));
            }
            ctx.http.get(&url).query(&params)
        } else {
            match cfg_str(config, "webhookContentType").as_str() {
                "form-data" => ctx
                    .http
                    .post(&url)
                    .multipart(reqwest::multipart::Form::new().text("data", data.to_string())),
                "custom" => {
                    let r = ctx
                        .http
                        .post(&url)
                        .body(render_template(&cfg_str(config, "webhookCustomBody"), ctx)?);
                    // axios' default content type for string bodies
                    r.header("content-type", "application/x-www-form-urlencoded")
                }
                _ => ctx.http.post(&url).json(&data),
            }
        };
        send(req.headers(headers)).await?;
        Ok(SENT.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::*;

    #[tokio::test]
    async fn json_down() {
        let m = mock(200, "OK").await;
        let c = cfg(
            json!({"webhookURL": format!("{}/hook", m.url), "webhookContentType": "json",
            "webhookAdditionalHeaders": "{\"Authorization\": \"Bearer x\"}"}),
        );
        assert_eq!(
            Webhook.send(&c, &ctx_down()).await.ok().as_deref(),
            Some(SENT)
        );
        let r = m.one();
        assert_eq!((r.method.as_str(), r.path()), ("POST", "/hook"));
        assert_eq!(r.header("authorization"), "Bearer x");
        let j = r.json();
        assert_eq!(j["msg"], "[My Site] [🔴 Down] connection refused");
        assert_eq!(j["heartbeat"]["status"], 0);
        assert_eq!(j["monitor"]["name"], "My Site");
    }

    #[tokio::test]
    async fn json_test_message_has_nulls() {
        let m = mock(200, "OK").await;
        let c = cfg(json!({"webhookURL": format!("{}/hook", m.url)}));
        Webhook.send(&c, &ctx_test()).await.ok();
        assert_eq!(
            m.one().json(),
            json!({"heartbeat": null, "monitor": null, "msg": "ruptime Testing"})
        );
    }

    #[tokio::test]
    async fn get_up() {
        let m = mock(200, "OK").await;
        let c = cfg(json!({"webhookURL": format!("{}/hook", m.url), "httpMethod": "GET"}));
        Webhook.send(&c, &ctx_up()).await.ok();
        let r = m.one();
        assert_eq!(r.method.as_str(), "GET");
        let q = r.query();
        assert_eq!(q[0], ("msg".into(), "[My Site] [✅ Up] 200 - OK".into()));
        assert_eq!(q[1].0, "heartbeat");
        assert_eq!(q[2].0, "monitor");
    }

    #[tokio::test]
    async fn form_data() {
        let m = mock(200, "OK").await;
        let c = cfg(
            json!({"webhookURL": format!("{}/hook", m.url), "webhookContentType": "form-data"}),
        );
        Webhook.send(&c, &ctx_test()).await.ok();
        let r = m.one();
        assert!(
            r.header("content-type")
                .starts_with("multipart/form-data; boundary=")
        );
        assert!(r.text().contains("name=\"data\""));
        assert!(r.text().contains("\"msg\":\"ruptime Testing\""));
    }

    #[tokio::test]
    async fn custom_body() {
        let m = mock(200, "OK").await;
        let c = cfg(
            json!({"webhookURL": format!("{}/hook", m.url), "webhookContentType": "custom",
            "webhookCustomBody": "{\"t\": \"{{ name }}\", \"b\": \"{{ msg }}\"}",
            "webhookAdditionalHeaders": "{\"Content-Type\": \"application/json\"}"}),
        );
        Webhook.send(&c, &ctx_down()).await.ok();
        let r = m.one();
        assert_eq!(r.header("content-type"), "application/json");
        assert_eq!(
            r.json(),
            json!({"t": "My Site", "b": "[My Site] [🔴 Down] connection refused"})
        );
    }

    #[tokio::test]
    async fn json_content_type_override_replaces() {
        let m = mock(200, "OK").await;
        let c = cfg(json!({"webhookURL": format!("{}/hook", m.url),
            "webhookAdditionalHeaders": "{\"content-type\": \"application/vnd.x+json\"}"}));
        Webhook.send(&c, &ctx_test()).await.ok();
        let r = m.one();
        assert_eq!(r.headers.get_all("content-type").iter().count(), 1);
        assert_eq!(r.header("content-type"), "application/vnd.x+json");
    }

    #[tokio::test]
    async fn bad_headers() {
        let c =
            cfg(json!({"webhookURL": "http://127.0.0.1:1/", "webhookAdditionalHeaders": "nope"}));
        let e = Webhook
            .send(&c, &ctx_test())
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(e.as_deref(), Some("Additional Headers is not a valid JSON"));
    }
    #[tokio::test]
    async fn monitor_secrets_never_leave() {
        use ruptime_plugin::notify_util::SENSITIVE_MONITOR_KEYS;
        let m = mock(200, "OK").await;
        let mut ctx = ctx_down();
        if let Some(mon) = ctx.monitor.as_mut() {
            mon.push_token = Some("SECRET-push".into());
            for k in SENSITIVE_MONITOR_KEYS {
                mon.config.insert((*k).into(), json!(format!("SECRET-{k}")));
            }
        }
        let url = format!("{}/hook", m.url);
        let tpl: String = SENSITIVE_MONITOR_KEYS
            .iter()
            .map(|k| format!("{{{{ monitorJSON.{k} }}}}"))
            .collect();
        for c in [
            json!({"webhookURL": url, "webhookContentType": "json"}),
            json!({"webhookURL": url, "webhookContentType": "form-data"}),
            json!({"webhookURL": url, "httpMethod": "get"}),
            json!({"webhookURL": url, "webhookContentType": "custom",
                "webhookCustomBody": format!("{tpl}|{{{{ monitorJSON }}}}|{{{{ monitorJSON.name }}}}")}),
        ] {
            let r = Webhook.send(&cfg(c), &ctx).await;
            assert_eq!(r.map_err(|e| e.to_string()).as_deref(), Ok(SENT));
        }
        let r = m.reqs();
        assert_eq!(r.len(), 4);
        for req in &r {
            let all = format!("{} {}", req.uri, req.text());
            assert!(!all.contains("SECRET"), "{all}");
        }
        assert_eq!(r[0].json()["monitor"]["includeSensitiveData"], false);
        assert!(r[0].json()["monitor"].get("pushToken").is_none());
        assert!(r[3].text().ends_with("|My Site"), "{}", r[3].text());
    }
}
