use kuma_core::JsonMap;
use serde_json::Value;

/// Evaluate an upstream-format condition expression tree against variables. Empty -> true.
pub fn evaluate(_conditions: &Value, _vars: &JsonMap) -> anyhow::Result<bool> {
    // STUB
    Ok(true)
}
