//! Monitor type `json-query`. Upstream: `server/model/monitor.js` `beat()` (json-query branch).
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{Field, JsonMap};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use serde_json::Value;

use crate::common::{cfg_str, js_display};
use crate::{http, jsonata};

pub struct JsonQuery;

/// Json query fields, shared with snmp.
pub fn json_query_fields() -> Vec<Field> {
    vec![
        Field::text("jsonPath", "Json Query Expression")
            .required()
            .default_value("$")
            .placeholder("$")
            .help("Parse and extract specific data from the server's JSON response using JSON query (jsonata.org) or use \"$\" for the raw response, if not expecting JSON. The result is then compared to the expected value, as strings."),
        Field::select(
            "jsonPathOperator",
            "Condition",
            &[(">", ">"), (">=", ">="), ("<", "<"), ("<=", "<="), ("!=", "!="), ("==", "=="), ("contains", "contains")],
        )
        .required()
        .default_value("=="),
        Field::text("expectedValue", "Expected Value").required(),
    ]
}

/// Evaluate the configured query; `Ok(msg)` when it passes.
pub async fn check_query(data: Value, cfg: &JsonMap) -> anyhow::Result<String> {
    let op = cfg_str(cfg, "jsonPathOperator").unwrap_or("");
    let expected = match cfg.get("expectedValue") {
        Some(Value::Null) | None => String::new(),
        Some(v) => js_display(v),
    };
    let (status, response) =
        jsonata::evaluate_json_query(data, cfg_str(cfg, "jsonPath"), op, &expected).await?;
    if status {
        Ok(format!(
            "JSON query passes (comparing {response} {op} {expected})"
        ))
    } else {
        anyhow::bail!("JSON query does not pass (comparing {response} {op} {expected})")
    }
}

#[async_trait]
impl MonitorType for JsonQuery {
    fn id(&self) -> &'static str {
        "json-query"
    }
    fn name(&self) -> &'static str {
        "HTTP(s) - Json Query"
    }
    fn common(&self) -> &'static [&'static str] {
        &["url"]
    }
    fn fields(&self) -> Vec<Field> {
        let mut f = json_query_fields();
        f.push(
            Field::bool("retryOnlyOnStatusCodeFailure", "Retry only on status code failure")
                .default_value(false)
                .help("When enabled, failed JSON queries go DOWN immediately; retries only apply to request failures."),
        );
        f.extend(http::http_fields());
        f
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let r = http::request(ctx).await?;
        // checking only the start of the body could pass a check the whole body would fail
        if r.truncated {
            return Err(r.fail(http::TRUNCATED.into()));
        }
        let data = serde_json::from_str(&r.body).unwrap_or_else(|_| Value::String(r.body.clone()));
        match check_query(data, &ctx.monitor.config).await {
            Ok(msg) => Ok(r.up(msg)),
            Err(e) => Err(r.fail(e.to_string())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::{ctx, response, serve};
    use serde_json::json;

    #[tokio::test]
    async fn passes_and_fails() {
        let url = serve(|_| response("200 OK", r#"{"status":"ok","load":0.5}"#)).await;
        let cfg = json!({"jsonPath": "status", "jsonPathOperator": "==", "expectedValue": "ok"});
        let ok = JsonQuery
            .check(&ctx("json-query", &url, cfg))
            .await
            .unwrap();
        assert_eq!(ok.msg, "JSON query passes (comparing ok == ok)");

        let cfg = json!({"jsonPath": "load", "jsonPathOperator": ">", "expectedValue": "1"});
        let err = JsonQuery
            .check(&ctx("json-query", &url, cfg))
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "JSON query does not pass (comparing 0.5 > 1)"
        );
    }

    #[tokio::test]
    async fn raw_text_with_dollar() {
        let url = serve(|_| response("200 OK", "pong")).await;
        let cfg = json!({"jsonPath": "$", "jsonPathOperator": "contains", "expectedValue": "on"});
        let ok = JsonQuery
            .check(&ctx("json-query", &url, cfg))
            .await
            .unwrap();
        assert_eq!(ok.msg, "JSON query passes (comparing pong contains on)");
    }
}
