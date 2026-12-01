//! Monitor conditions (upstream server/monitor-conditions): expression tree, operators, evaluator.
//! Operators keep JavaScript semantics: string operators use strict equality, numeric ones coerce
//! the expected value with `Number()`, and string methods on non-strings are errors.
use anyhow::{anyhow, bail};
use ruptime_core::JsonMap;
use serde_json::Value;

/// Operator ids in upstream `operatorMap` order (used in the "Expected one of" error).
pub const OPERATORS: [&str; 14] = [
    "equals",
    "not_equals",
    "contains",
    "not_contains",
    "starts_with",
    "not_starts_with",
    "ends_with",
    "not_ends_with",
    "num_equals",
    "num_not_equals",
    "lt",
    "gt",
    "lte",
    "gte",
];

/// Evaluate an upstream-format condition expression tree against variables. Empty -> true.
/// An array-valued variable (e.g. every DNS record) passes when the tree passes for ANY element,
/// like upstream DNS's `dnsRes.some(record => evaluate({record}))`.
pub fn evaluate(conditions: &Value, vars: &JsonMap) -> anyhow::Result<bool> {
    match conditions {
        Value::Null => Ok(true),
        Value::Array(list) if list.is_empty() => Ok(true),
        Value::Array(list) => evaluate_any(list, vars),
        // Stored as a JSON string (upstream column format).
        Value::String(s) => evaluate(&serde_json::from_str(s)?, vars),
        _ => bail!("Monitor conditions must be an array"),
    }
}

/// Expand the first array-valued variable into one evaluation per element (recursively for more).
fn evaluate_any(tree: &[Value], vars: &JsonMap) -> anyhow::Result<bool> {
    let Some((key, items)) = vars
        .iter()
        .find_map(|(k, v)| v.as_array().map(|a| (k.clone(), a.clone())))
    else {
        return evaluate_group(tree, vars);
    };
    let mut one = vars.clone();
    for item in items {
        one.insert(key.clone(), item);
        if evaluate_any(tree, &one)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn is_or(node: &Value) -> bool {
    node.get("andOr").and_then(Value::as_str) == Some("or")
}

/// Upstream `evaluateExpressionGroup`: every child is evaluated (no short-circuit).
fn evaluate_group(children: &[Value], vars: &JsonMap) -> anyhow::Result<bool> {
    let mut result: Option<bool> = None;
    for child in children {
        let child_result = match child.get("type").and_then(Value::as_str) {
            Some("group") => {
                let list = child
                    .get("children")
                    .and_then(Value::as_array)
                    .map(Vec::as_slice)
                    .unwrap_or(&[]);
                if list.is_empty() {
                    bail!("ConditionExpressionGroup must contain at least one child.");
                }
                evaluate_group(list, vars)?
            }
            Some("expression") => evaluate_expression(child, vars)?,
            // processMonitorConditions skips unknown node types.
            _ => continue,
        };
        result = Some(match result {
            None => child_result,
            Some(r) if is_or(child) => r || child_result,
            Some(r) => r && child_result,
        });
    }
    result.ok_or_else(|| anyhow!("ConditionExpressionGroup must contain at least one child."))
}

fn evaluate_expression(expr: &Value, vars: &JsonMap) -> anyhow::Result<bool> {
    let operator = expr
        .get("operator")
        .and_then(Value::as_str)
        .unwrap_or("undefined");
    let variable = expr
        .get("variable")
        .and_then(Value::as_str)
        .unwrap_or("undefined");
    let value = expr.get("value").unwrap_or(&Value::Null);
    if !OPERATORS.contains(&operator) {
        bail!(
            "Unexpected expression operator ID '{operator}'. Expected one of [{}]",
            OPERATORS.join(",")
        );
    }
    let var = vars
        .get(variable)
        .ok_or_else(|| anyhow!("Variable missing in context: {variable}"))?;
    test_operator(operator, var, value)
}

/// JavaScript `Number(v)`.
fn js_number(v: &Value) -> f64 {
    match v {
        Value::Number(n) => n.as_f64().unwrap_or(f64::NAN),
        Value::String(s) => {
            let t = s.trim();
            if t.is_empty() {
                0.0
            } else {
                t.parse().unwrap_or(f64::NAN)
            }
        }
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Null => 0.0,
        _ => f64::NAN,
    }
}

/// JavaScript `String(v)`.
pub(crate) fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        Value::Array(a) => a
            .iter()
            .map(|x| {
                if x.is_null() {
                    String::new()
                } else {
                    js_string(x)
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".into(),
        other => other.to_string(),
    }
}

/// JavaScript `===`.
fn strict_eq(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x.as_f64() == y.as_f64(),
        (Value::Array(_), Value::Array(_)) | (Value::Object(_), Value::Object(_)) => false,
        _ => a == b,
    }
}

fn as_str<'a>(v: &'a Value, op: &str) -> anyhow::Result<&'a str> {
    v.as_str()
        .ok_or_else(|| anyhow!("variable.{op} is not a function"))
}

fn test_operator(op: &str, var: &Value, value: &Value) -> anyhow::Result<bool> {
    let num = || js_number(value);
    let var_num = || js_number(var);
    Ok(match op {
        "equals" => strict_eq(var, value),
        "not_equals" => !strict_eq(var, value),
        "contains" | "not_contains" => {
            let found = match var {
                Value::Array(a) => a.iter().any(|x| strict_eq(x, value)),
                Value::String(s) => s.contains(&js_string(value)),
                _ => bail!("variable.indexOf is not a function"),
            };
            found == (op == "contains")
        }
        "starts_with" => as_str(var, "startsWith")?.starts_with(&js_string(value)),
        "not_starts_with" => !as_str(var, "startsWith")?.starts_with(&js_string(value)),
        "ends_with" => as_str(var, "endsWith")?.ends_with(&js_string(value)),
        "not_ends_with" => !as_str(var, "endsWith")?.ends_with(&js_string(value)),
        // `variable === Number(value)`: no coercion of the variable.
        "num_equals" => var.is_number() && var_num() == num(),
        "num_not_equals" => !(var.is_number() && var_num() == num()),
        "lt" => var_num() < num(),
        "gt" => var_num() > num(),
        "lte" => var_num() <= num(),
        "gte" => var_num() >= num(),
        _ => bail!("Unexpected expression operator ID '{op}'"),
    })
}

#[cfg(test)]
mod tests {
    //! Ported from upstream test/backend-test/monitor-conditions.
    use super::*;
    use serde_json::json;

    fn op(id: &str, var: Value, value: Value) -> bool {
        test_operator(id, &var, &value).unwrap_or_else(|e| panic!("{id}: {e}"))
    }

    fn expr(variable: &str, operator: &str, value: &str, and_or: &str) -> Value {
        json!({"type": "expression", "variable": variable, "operator": operator, "value": value, "andOr": and_or})
    }

    fn vars(record: &str) -> JsonMap {
        let mut m = JsonMap::new();
        m.insert("record".into(), json!(record));
        m
    }

    fn eval(tree: &Value, record: &str) -> bool {
        evaluate(tree, &vars(record)).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn string_equals() {
        assert!(op(
            "equals",
            json!("mx1.example.com"),
            json!("mx1.example.com")
        ));
        assert!(!op(
            "equals",
            json!("mx1.example.com"),
            json!("mx1.example.org")
        ));
        assert!(!op("equals", json!("1"), json!(1)));
    }

    #[test]
    fn string_not_equals() {
        assert!(op(
            "not_equals",
            json!("mx1.example.com"),
            json!("mx1.example.org")
        ));
        assert!(!op(
            "not_equals",
            json!("mx1.example.com"),
            json!("mx1.example.com")
        ));
        assert!(op("not_equals", json!(1), json!("1")));
    }

    #[test]
    fn contains_scalar_and_array() {
        assert!(op(
            "contains",
            json!("mx1.example.org"),
            json!("example.org")
        ));
        assert!(!op(
            "contains",
            json!("mx1.example.org"),
            json!("example.com")
        ));
        assert!(op("contains", json!(["example.org"]), json!("example.org")));
        assert!(!op(
            "contains",
            json!(["example.org"]),
            json!("example.com")
        ));
    }

    #[test]
    fn not_contains_scalar_and_array() {
        assert!(op("not_contains", json!("example.org"), json!(".com")));
        assert!(!op("not_contains", json!("example.org"), json!(".org")));
        assert!(op(
            "not_contains",
            json!(["example.org"]),
            json!("example.com")
        ));
        assert!(!op(
            "not_contains",
            json!(["example.org"]),
            json!("example.org")
        ));
    }

    #[test]
    fn starts_and_ends_with() {
        assert!(op("starts_with", json!("mx1.example.com"), json!("mx1")));
        assert!(!op("starts_with", json!("mx1.example.com"), json!("mx2")));
        assert!(op(
            "not_starts_with",
            json!("mx1.example.com"),
            json!("mx2")
        ));
        assert!(!op(
            "not_starts_with",
            json!("mx1.example.com"),
            json!("mx1")
        ));
        assert!(op(
            "ends_with",
            json!("mx1.example.com"),
            json!("example.com")
        ));
        assert!(!op(
            "ends_with",
            json!("mx1.example.com"),
            json!("example.net")
        ));
        assert!(op(
            "not_ends_with",
            json!("mx1.example.com"),
            json!("example.net")
        ));
        assert!(!op(
            "not_ends_with",
            json!("mx1.example.com"),
            json!("example.com")
        ));
    }

    #[test]
    fn numeric_operators() {
        assert!(op("num_equals", json!(1), json!(1)));
        assert!(op("num_equals", json!(1), json!("1")));
        assert!(!op("num_equals", json!(1), json!("2")));
        assert!(op("num_not_equals", json!(1), json!("2")));
        assert!(!op("num_not_equals", json!(1), json!("1")));
        assert!(op("lt", json!(1), json!(2)));
        assert!(op("lt", json!(1), json!("2")));
        assert!(!op("lt", json!(1), json!(1)));
        assert!(op("gt", json!(2), json!(1)));
        assert!(op("gt", json!(2), json!("1")));
        assert!(!op("gt", json!(1), json!(1)));
        assert!(op("lte", json!(1), json!(1)));
        assert!(op("lte", json!(1), json!(2)));
        assert!(op("lte", json!(1), json!("2")));
        assert!(!op("lte", json!(1), json!(0)));
        assert!(op("gte", json!(1), json!(1)));
        assert!(op("gte", json!(2), json!(1)));
        assert!(op("gte", json!(2), json!("2")));
        assert!(!op("gte", json!(2), json!(3)));
        // Non-numeric compares false, like NaN in JS.
        assert!(!op("lt", json!(1), json!("abc")));
    }

    #[test]
    fn string_operator_on_number_is_error() {
        assert!(test_operator("starts_with", &json!(1), &json!("1")).is_err());
    }

    #[test]
    fn evaluate_expression_matches() {
        let tree = json!([expr("record", "contains", "mx1.example.com", "and")]);
        assert!(eval(&tree, "mx1.example.com"));
        assert!(!eval(&tree, "mx2.example.com"));
    }

    #[test]
    fn unknown_operator_lists_valid_ones() {
        let tree = json!([expr("record", "no_such_operator", "mx1.example.com", "and")]);
        let err = evaluate(&tree, &vars("mx1.example.com"))
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert!(
            err.starts_with(
                "Unexpected expression operator ID 'no_such_operator'. Expected one of ["
            ),
            "{err}"
        );
        assert!(err.contains(",contains,") && err.ends_with(']'), "{err}");
    }

    #[test]
    fn missing_variable_is_error() {
        let tree = json!([expr("other", "contains", "x", "and")]);
        let err = evaluate(&tree, &vars("x"))
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        assert_eq!(err, "Variable missing in context: other");
    }

    #[test]
    fn and_logic() {
        let tree = json!([
            expr("record", "contains", "mx1.", "and"),
            expr("record", "contains", "example.com", "and")
        ]);
        assert!(eval(&tree, "mx1.example.com"));
        assert!(!eval(&tree, "mx1."));
        assert!(!eval(&tree, "example.com"));
    }

    #[test]
    fn or_logic() {
        let tree = json!([
            expr("record", "contains", "example.com", "and"),
            expr("record", "contains", "example.org", "or")
        ]);
        assert!(eval(&tree, "example.com"));
        assert!(eval(&tree, "example.org"));
        assert!(!eval(&tree, "example.net"));
    }

    #[test]
    fn nested_groups() {
        let tree = json!([
            expr("record", "contains", "mx1.", "and"),
            {"type": "group", "andOr": "and", "children": [
                expr("record", "contains", "example.com", "and"),
                expr("record", "contains", "example.org", "or"),
            ]},
        ]);
        assert!(!eval(&tree, "mx1."));
        assert!(eval(&tree, "mx1.example.com"));
        assert!(eval(&tree, "mx1.example.org"));
        assert!(!eval(&tree, "example.com"));
        assert!(!eval(&tree, "example.org"));
        assert!(!eval(&tree, "mx1.example.net"));
    }

    /// test-expressions.js (fromMonitor): a deep tree stored as a JSON string.
    #[test]
    fn from_monitor_string() {
        let tree = json!([
            {"type": "expression", "andOr": "and", "operator": "contains", "value": "foo", "variable": "record"},
            {"type": "group", "andOr": "and", "children": [
                {"type": "expression", "andOr": "and", "operator": "contains", "value": "bar", "variable": "record"},
                {"type": "group", "andOr": "and", "children": [
                    {"type": "expression", "andOr": "and", "operator": "contains", "value": "car", "variable": "record"},
                ]},
            ]},
        ]);
        let stored = Value::String(tree.to_string());
        assert!(eval(&stored, "foo bar car"));
        assert!(!eval(&stored, "foo bar"));
    }

    #[test]
    fn array_variable_passes_when_any_element_matches() {
        let tree = json!([
            expr("record", "contains", "mx1.", "and"),
            expr("record", "ends_with", ".com", "and")
        ]);
        let mut v = JsonMap::new();
        v.insert(
            "record".into(),
            json!(["mx2.example.com", "mx1.example.com"]),
        );
        assert!(evaluate(&tree, &v).unwrap_or(false));
        // The whole tree must hold for one element, not each expression for some element.
        v.insert(
            "record".into(),
            json!(["mx1.example.org", "mx2.example.com"]),
        );
        assert!(!evaluate(&tree, &v).unwrap_or(true));
        v.insert("record".into(), json!([]));
        assert!(!evaluate(&tree, &v).unwrap_or(true));
    }

    #[test]
    fn empty_is_true_and_empty_group_is_error() {
        assert!(eval(&json!([]), "x"));
        assert!(evaluate(&json!([{"type": "group", "children": []}]), &vars("x")).is_err());
    }
}
