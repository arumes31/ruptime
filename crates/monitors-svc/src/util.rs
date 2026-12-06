//! Small helpers shared by the monitor types of this crate.
use std::time::Instant;

use ruptime_plugin::ruptime_core::{ConditionVariable, JsonMap, Monitor};
use serde_json::Value;

/// String config value; numbers and bools are stringified, missing/null is "".
pub fn cfg_str(m: &Monitor, key: &str) -> String {
    match m.config.get(key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Null) | None => String::new(),
        Some(v) => v.to_string(),
    }
}

/// Truthy config value (JS-style: true, non-zero numbers, non-empty strings other than "false"/"0").
pub fn cfg_bool(m: &Monitor, key: &str) -> bool {
    match m.config.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty() && s != "false" && s != "0",
        _ => false,
    }
}

/// A config value that upstream stores as a JSON-encoded string (e.g. `["a","b"]`) but the
/// generic form may store as a real JSON value.
pub fn cfg_json(m: &Monitor, key: &str) -> Result<Value, serde_json::Error> {
    match m.config.get(key) {
        Some(Value::String(s)) => serde_json::from_str(s),
        Some(v) => Ok(v.clone()),
        None => Ok(Value::Null),
    }
}

/// Upstream `hasConditions`: the conditions tree has at least one child.
pub fn has_conditions(m: &Monitor) -> bool {
    m.conditions.as_array().is_some_and(|a| !a.is_empty())
}

pub fn elapsed_ms(start: Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

/// `interval * 0.8` seconds, the deadline upstream gives most subscribe/produce style checks.
pub fn interval_deadline(m: &Monitor) -> std::time::Duration {
    std::time::Duration::from_secs_f64((f64::from(m.interval.max(1)) * 0.8).max(0.1))
}

const STRING_OPS: &[&str] = &[
    "equals",
    "not_equals",
    "contains",
    "not_contains",
    "starts_with",
    "not_starts_with",
    "ends_with",
    "not_ends_with",
];
const NUMBER_OPS: &[&str] = &["num_equals", "num_not_equals", "lt", "gt", "lte", "gte"];

pub fn string_var(id: &str) -> ConditionVariable {
    ConditionVariable {
        id: id.into(),
        operators: STRING_OPS.iter().map(|s| (*s).into()).collect(),
    }
}

pub fn string_number_var(id: &str) -> ConditionVariable {
    let mut v = string_var(id);
    v.operators.extend(NUMBER_OPS.iter().map(|s| (*s).into()));
    v
}

/// Vars map with a single `result` entry (SQL types with conditions).
pub fn result_vars(result: String) -> JsonMap {
    let mut vars = JsonMap::new();
    vars.insert("result".into(), Value::String(result));
    vars
}

/// Shape check of a SQL result for the conditions path (upstream `*QuerySingleValue`).
pub fn single_value_shape(rows: usize, columns: usize) -> anyhow::Result<()> {
    if rows == 0 {
        anyhow::bail!("Query returned no results");
    }
    if rows > 1 {
        anyhow::bail!("Multiple values were found, expected only one value");
    }
    if columns > 1 {
        anyhow::bail!("Multiple columns were found, expected only one value");
    }
    Ok(())
}

/// Default SQL query when the user left it empty.
pub fn query_or<'a>(m: &'a Monitor, default: &'a str) -> &'a str {
    match m.config.get("databaseQuery").and_then(Value::as_str) {
        Some(q) if !q.trim().is_empty() => q,
        _ => default,
    }
}

/// Truncate command output like upstream (200 chars + "...").
pub fn truncate_output(s: &str) -> String {
    let t = s.trim();
    match t.char_indices().nth(200) {
        Some((i, _)) => format!("{}...", &t[..i]),
        None => t.to_string(),
    }
}

/// Evaluate a JSONata expression (upstream `jsonataSandbox`); `None` is JS `undefined`.
pub fn jsonata(expr: &str, data: &Value) -> anyhow::Result<Option<Value>> {
    let compiled = jsonata_core::Expression::compile(expr).map_err(|e| anyhow::anyhow!("{e}"))?;
    let out = compiled
        .evaluate(&jsonata_core::value::JValue::from(data.clone()))
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok((!out.is_undefined()).then(|| Value::from(&out)))
}

/// JavaScript `String(value)` / `value.toString()`.
pub fn js_string(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0.0 && f.abs() < 1e21 && n.is_f64() => format!("{f:.0}"),
            _ => n.to_string(),
        },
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
    }
}

/// JavaScript truthiness.
pub fn js_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0 && !f.is_nan()),
        Value::String(s) => !s.is_empty(),
        Value::Array(_) | Value::Object(_) => true,
    }
}

/// First reply time (ms) in the output of the system `ping` (Linux, macOS, BusyBox, Windows in any
/// language): the number between the last `=`/`<` and an `ms` unit.
fn ping_time(output: &str) -> Option<f64> {
    output.lines().find_map(|line| {
        line.match_indices("ms").find_map(|(i, _)| {
            let head = line[..i].trim_end();
            head[head.rfind(['=', '<'])? + 1..].trim().parse().ok()
        })
    })
}

/// One ICMP echo with the system `ping`, like the ping monitor type with upstream's defaults
/// (1 packet, numeric, 2 s per reply, 10 s overall). Returns the reply time in ms.
pub async fn system_ping(host: &str) -> anyhow::Result<f64> {
    let host = host.trim_matches(|c| c == '[' || c == ']');
    // The host becomes a command argument: nothing that could be read as an option.
    if host.is_empty()
        || host.starts_with('-')
        || !host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".:-_%".contains(c))
    {
        anyhow::bail!("Invalid ping target");
    }
    let (exe, args): (String, &[&str]) = if cfg!(windows) {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        (
            format!(r"{root}\system32\ping.exe"),
            &["-n", "1", "-w", "2000"],
        )
    } else if cfg!(target_os = "macos") {
        (
            if host.contains(':') {
                "/sbin/ping6"
            } else {
                "/sbin/ping"
            }
            .into(),
            if host.contains(':') {
                &["-n", "-c", "1"]
            } else {
                &["-n", "-c", "1", "-W", "2000", "-t", "10"]
            },
        )
    } else {
        ("ping".into(), &["-n", "-c", "1", "-W", "2", "-w", "10"])
    };
    let out = tokio::time::timeout(
        std::time::Duration::from_secs(15),
        tokio::process::Command::new(exe)
            .args(args)
            .arg(host)
            .env("LANG", "C")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| anyhow::anyhow!("ping timed out"))??;
    ping_time(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| anyhow::anyhow!("No ping reply"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn mon(config: Value) -> Monitor {
        Monitor {
            config: config.as_object().cloned().unwrap_or_default(),
            ..Default::default()
        }
    }

    #[test]
    fn config_getters() {
        let m = mon(
            json!({"a": "x", "n": 5, "b": true, "s": "false", "arr": "[\"h:1\"]", "arr2": ["h:2"]}),
        );
        assert_eq!(cfg_str(&m, "a"), "x");
        assert_eq!(cfg_str(&m, "n"), "5");
        assert_eq!(cfg_str(&m, "missing"), "");
        assert!(cfg_bool(&m, "b"));
        assert!(cfg_bool(&m, "n"));
        assert!(!cfg_bool(&m, "s"));
        assert_eq!(cfg_json(&m, "arr").ok(), Some(json!(["h:1"])));
        assert_eq!(cfg_json(&m, "arr2").ok(), Some(json!(["h:2"])));
    }

    #[test]
    fn single_value_errors() {
        assert_eq!(
            single_value_shape(0, 1).unwrap_err().to_string(),
            "Query returned no results"
        );
        assert!(
            single_value_shape(2, 1)
                .unwrap_err()
                .to_string()
                .starts_with("Multiple values")
        );
        assert!(
            single_value_shape(1, 2)
                .unwrap_err()
                .to_string()
                .starts_with("Multiple columns")
        );
        assert!(single_value_shape(1, 1).is_ok());
    }

    #[test]
    fn jsonata_and_js_semantics() {
        let data = json!({"a": {"b": 1.0}, "s": "x", "arr": [1, 2]});
        assert_eq!(
            jsonata("a.b", &data).unwrap().map(|v| js_string(&v)),
            Some("1".into())
        );
        assert_eq!(jsonata("missing", &data).unwrap(), None);
        assert_eq!(js_string(&json!([1, "a", null])), "1,a,");
        assert_eq!(js_string(&json!(1.5)), "1.5");
        assert_eq!(js_string(&json!({"k": 1})), "[object Object]");
        assert!(js_truthy(&json!([])));
        assert!(!js_truthy(&json!(0)));
        assert!(!js_truthy(&json!("")));
    }

    #[test]
    fn truncation() {
        assert_eq!(truncate_output(" ok "), "ok");
        let long = "x".repeat(250);
        assert_eq!(truncate_output(&long).len(), 203);
    }

    #[test]
    fn ping_reply_times() {
        let t = |s| ping_time(s);
        assert_eq!(
            t(
                "PING ms.example.com (1.2.3.4) 56(84) bytes of data.\n64 bytes from 1.2.3.4: icmp_seq=1 ttl=57 time=12.3 ms\n\n--- 1.2.3.4 ping statistics ---\n1 packets transmitted, 1 received, 0% packet loss, time 0ms\nrtt min/avg/max/mdev = 12.3/12.3/12.3/0.000 ms"
            ),
            Some(12.3)
        );
        assert_eq!(
            t(
                "Pinging 1.2.3.4 with 32 bytes of data:\r\nReply from 1.2.3.4: bytes=32 time<1ms TTL=128\r\n"
            ),
            Some(1.0)
        );
        assert_eq!(
            t("Antwort von 1.2.3.4: Bytes=32 Zeit=7ms TTL=57"),
            Some(7.0)
        );
        assert_eq!(
            t("Pinging 1.2.3.4 with 32 bytes of data:\r\nRequest timed out.\r\n"),
            None
        );
        assert_eq!(
            t("1 packets transmitted, 0 received, 100% packet loss, time 0ms"),
            None
        );
    }

    #[tokio::test]
    async fn ping_rejects_option_like_hosts() {
        assert!(system_ping("-f").await.is_err());
        assert!(system_ping("a b").await.is_err());
        assert!(system_ping("").await.is_err());
    }
}
