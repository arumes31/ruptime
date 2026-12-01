//! Port of upstream `server/jsonata-sandbox.js` on top of the pure-Rust `jsonata-core` engine.
//! jsonata-core evaluates in Rust (no host JS realm), so the vm sandbox upstream needs for
//! jsonata#859 has no equivalent here; the guardrails (timeout/stack/sequence) are kept.
use jsonata_core::evaluator::{Context, Evaluator, EvaluatorOptions};
use serde_json::{Value, json};

use crate::common::{js_display, js_stringify, truncate};

/// Upstream JSONATA_GUARDRAILS = { timeout: 1000, stack: 500, sequence: 10000 }.
fn options() -> EvaluatorOptions {
    EvaluatorOptions {
        timeout_ms: Some(1000),
        max_stack_depth: Some(500),
        max_sequence_length: Some(10_000),
        ..Default::default()
    }
}

/// Evaluate a JSONata expression. `Ok(None)` means the result is `undefined`.
pub fn evaluate_sync(expression: &str, data: &Value) -> anyhow::Result<Option<Value>> {
    let ast = jsonata_core::parser::parse(expression).map_err(|e| anyhow::anyhow!("{e}"))?;
    let input = jsonata_core::value::JValue::from(data.clone());
    let result = Evaluator::with_options(Context::new(), options())
        .evaluate(&ast, &input)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    if result.is_undefined() {
        return Ok(None);
    }
    Ok(Some(serde_json::to_value(&result)?))
}

/// Runs off the async runtime: an expression may spin until its 1 s timeout.
pub async fn evaluate(expression: String, data: Value) -> anyhow::Result<Option<Value>> {
    tokio::task::spawn_blocking(move || evaluate_sync(&expression, &data)).await?
}

/// Upstream `evaluateJsonQuery`: returns (passes, response shown in the message).
pub async fn evaluate_json_query(
    data: Value,
    json_path: Option<&str>,
    operator: &str,
    expected: &str,
) -> anyhow::Result<(bool, String)> {
    // A body that is itself JSON text is parsed first.
    let mut response = match &data {
        Value::String(s) => serde_json::from_str(s).unwrap_or(data),
        _ => data,
    };
    let mut undefined = false;
    let inner = async {
        if let Some(path) = json_path.filter(|p| !p.is_empty()) {
            match evaluate(path.to_string(), response.clone()).await? {
                Some(v) => response = v,
                None => {
                    undefined = true;
                    response = Value::Null;
                }
            }
        }
        match &response {
            Value::Null => anyhow::bail!(
                "Empty or undefined response. Check query syntax and response structure"
            ),
            Value::Array(_) => {
                let s = js_stringify(&response);
                let shown = truncate(&s, 25, 25, "...]");
                anyhow::bail!(
                    "JSON query returned the array {shown}, but a primitive value is required. Modify your query to return a single value via [0] to get the first element or use an aggregation like $count(), $sum() or $boolean()."
                )
            }
            Value::Object(_) => anyhow::bail!(
                "The post-JSON query evaluated response from the server is of type object, which cannot be directly compared to the expected value"
            ),
            _ => {}
        }
        let expression = match operator {
            ">" | ">=" | "<" | "<=" => format!("$number($.value) {operator} $number($.expected)"),
            "!=" => "$.value != $.expected".into(),
            "==" => "$.value = $.expected".into(),
            "contains" => "$contains($.value, $.expected)".into(),
            _ => anyhow::bail!("Invalid condition {operator}"),
        };
        let status = evaluate(
            expression,
            json!({ "value": js_display(&response), "expected": expected }),
        )
        .await?;
        let Some(status) = status else {
            anyhow::bail!(
                "Query evaluation returned undefined. Check query syntax and the structure of the response data"
            )
        };
        Ok(status.as_bool().unwrap_or(false))
    };
    match inner.await {
        Ok(status) => Ok((status, js_display(&response))),
        Err(e) => {
            let s = if undefined {
                "undefined".to_string()
            } else {
                js_stringify(&response)
            };
            // upstream checks > 50 but keeps 100 characters
            let shown = if s.chars().count() > 50 {
                truncate(&s, 0, 100, "… (truncated)")
            } else {
                s
            };
            anyhow::bail!("Error evaluating JSON query: {e}. Response from server was: {shown}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Ported from upstream test/backend-test/test-jsonata-sandbox.js
    #[test]
    fn evaluates_data_queries() {
        assert_eq!(
            evaluate_sync("$.data.temp", &json!({"data": {"temp": 21}}))
                .ok()
                .flatten(),
            Some(json!(21))
        );
        assert_eq!(
            evaluate_sync("$count($.items)", &json!({"items": [1, 2, 3]}))
                .ok()
                .flatten(),
            Some(json!(3))
        );
        assert_eq!(
            evaluate_sync("$.items[0].name", &json!({"items": [{"name": "a"}]}))
                .ok()
                .flatten(),
            Some(json!("a"))
        );
    }

    #[test]
    fn keeps_functions_lambdas_and_transforms() {
        let r = evaluate_sync(
            "$map($.items, function($v){ $v * 2 })",
            &json!({"items": [1, 2]}),
        )
        .ok()
        .flatten();
        assert_eq!(r, Some(json!([2, 4])));
        let r = evaluate_sync(
            r#"$.items ~> | $ | {"double": float * 2} |"#,
            &json!({"items": [{"float": 1.5}]}),
        )
        .ok()
        .flatten();
        assert_eq!(r, Some(json!([{"float": 1.5, "double": 3}])));
    }

    #[test]
    fn stops_runaway_expressions() {
        assert!(evaluate_sync("( $inf := function(){ $inf() }; $inf() )", &json!({})).is_err());
    }

    #[tokio::test]
    async fn evaluate_json_query_cases() {
        let ok = evaluate_json_query(json!(r#"{"temp":21}"#), Some("$.temp"), ">", "20")
            .await
            .ok();
        assert_eq!(ok, Some((true, "21".to_string())));
        let eq = evaluate_json_query(json!({"status": "up"}), Some("$.status"), "==", "up")
            .await
            .ok();
        assert_eq!(eq, Some((true, "up".to_string())));
        let ne = evaluate_json_query(json!({"status": "down"}), Some("status"), "==", "up")
            .await
            .ok();
        assert_eq!(ne, Some((false, "down".to_string())));
        let contains = evaluate_json_query(json!("hello world"), Some("$"), "contains", "world")
            .await
            .ok();
        assert_eq!(contains, Some((true, "hello world".to_string())));

        let err = evaluate_json_query(json!({"a": [1, 2, 3]}), Some("a"), "==", "1")
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            err.as_deref(),
            Some(
                "Error evaluating JSON query: JSON query returned the array [1,2,3], but a primitive value is required. Modify your query to return a single value via [0] to get the first element or use an aggregation like $count(), $sum() or $boolean().. Response from server was: [1,2,3]"
            )
        );
        let missing = evaluate_json_query(json!({}), Some("$.nope"), "==", "1")
            .await
            .err()
            .map(|e| e.to_string());
        assert_eq!(
            missing.as_deref(),
            Some(
                "Error evaluating JSON query: Empty or undefined response. Check query syntax and response structure. Response from server was: undefined"
            )
        );
    }
}
