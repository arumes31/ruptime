//! Monitor type `mongodb`. Upstream: server/monitor-types/mongodb.js.
use mongodb::bson::{Bson, Document, doc};
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use serde_json::Value;

use crate::util::{cfg_str, js_string, js_truthy, jsonata};

pub struct Mongodb;

async fn run_command(conn: &str, command: Document) -> anyhow::Result<Value> {
    let client = mongodb::Client::with_uri_str(conn).await?;
    let db = client
        .default_database()
        .unwrap_or_else(|| client.database("test"));
    let res = db.run_command(command).await;
    client.shutdown().await;
    Ok(Bson::Document(res?).into_relaxed_extjson())
}

/// Upstream logic after the command ran: `ok` check, optional JSONata query, optional expected value.
fn evaluate(mut result: Value, json_path: &str, expected: &str) -> anyhow::Result<String> {
    if result.get("ok").and_then(Value::as_f64) != Some(1.0) {
        anyhow::bail!("MongoDB command failed");
    }
    let mut msg = "Command executed successfully";
    if !json_path.is_empty() {
        match jsonata(json_path, &result)? {
            Some(v) if js_truthy(&v) => {
                result = v;
                msg = "Command executed successfully and the jsonata expression produces a result.";
            }
            _ => anyhow::bail!("Queried value not found."),
        }
    }
    if !expected.is_empty() {
        if js_string(&result) == expected {
            msg = "Command executed successfully and expected value was found";
        } else {
            anyhow::bail!(
                "Query executed, but value is not equal to expected value, value was: [{result}]"
            );
        }
    }
    Ok(msg.into())
}

#[async_trait]
impl MonitorType for Mongodb {
    fn id(&self) -> &'static str {
        "mongodb"
    }
    fn name(&self) -> &'static str {
        "MongoDB"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("databaseConnectionString", "Connection String")
                .required()
                .placeholder("mongodb://username:password@host:port/database")
                .default_value("mongodb://username:password@host:port/database"),
            Field::textarea("databaseQuery", "Command")
                .placeholder("Example: { \"ping\": 1 }")
                .help("A MongoDB database command, see the MongoDB documentation."),
            Field::text("jsonPath", "Json Query")
                .help("JSONata expression applied to the command result."),
            Field::text("expectedValue", "Expected Value"),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let m = &ctx.monitor;
        let query = cfg_str(m, "databaseQuery");
        let command = if query.is_empty() {
            doc! { "ping": 1 }
        } else {
            let v: Value = serde_json::from_str(&query)
                .map_err(|e| anyhow::anyhow!("Invalid JSON in database query: {e}"))?;
            match Bson::try_from(v)? {
                Bson::Document(d) => d,
                _ => anyhow::bail!("Invalid JSON in database query: not an object"),
            }
        };
        let start = std::time::Instant::now();
        let result = run_command(&cfg_str(m, "databaseConnectionString"), command).await?;
        let ping = Some(crate::util::elapsed_ms(start));
        let msg = evaluate(
            result,
            &cfg_str(m, "jsonPath"),
            &cfg_str(m, "expectedValue"),
        )?;
        Ok(CheckResult::up(msg, ping))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn evaluate_messages() {
        assert_eq!(
            evaluate(json!({"ok": 1.0}), "", "").unwrap(),
            "Command executed successfully"
        );
        assert_eq!(
            evaluate(json!({"ok": 0}), "", "").unwrap_err().to_string(),
            "MongoDB command failed"
        );
        let r = json!({"ok": 1, "version": "7.0.1"});
        assert!(
            evaluate(r.clone(), "version", "")
                .unwrap()
                .contains("jsonata expression produces a result")
        );
        assert_eq!(
            evaluate(r.clone(), "missing", "").unwrap_err().to_string(),
            "Queried value not found."
        );
        assert!(
            evaluate(r.clone(), "version", "7.0.1")
                .unwrap()
                .contains("expected value was found")
        );
        assert_eq!(
            evaluate(r, "version", "6").unwrap_err().to_string(),
            "Query executed, but value is not equal to expected value, value was: [\"7.0.1\"]"
        );
    }
}
