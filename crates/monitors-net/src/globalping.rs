//! Monitor type `globalping`. Upstream: `server/monitor-types/globalping.js` (globalping client
//! library); here the REST API is called directly: POST /v1/measurements, then poll
//! GET /v1/measurements/:id until it is no longer "in-progress".
//! The API token is the `globalpingApiToken` setting.
use std::time::Duration;

use chrono::{DateTime, Utc};
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{CertInfo, Field, Monitor};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType, TlsInfo};
use serde_json::{Map, Value, json};

use crate::common::{self, cfg_bool, cfg_num, cfg_str};
use crate::json_query;

pub struct Globalping;

const API: &str = "https://api.globalping.io/v1";
const CREDITS_LINK: &str = "https://dash.globalping.io?view=add-credits";

pub fn format_probe_location(probe: &Value) -> String {
    let s = |k: &str| {
        probe
            .get(k)
            .map(common::js_display)
            .unwrap_or_else(|| "undefined".into())
    };
    // a tag ending in a digit is likely a region code
    let tag = probe
        .get("tags")
        .and_then(Value::as_array)
        .and_then(|tags| {
            tags.iter()
                .filter_map(Value::as_str)
                .find(|t| t.ends_with(|c: char| c.is_ascii_digit()))
        });
    let state = probe
        .get("state")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    format!(
        "{}{}, {}, {}, {} (AS{}){}",
        s("city"),
        state.map(|st| format!(" ({st})")).unwrap_or_default(),
        s("country"),
        s("continent"),
        s("network"),
        s("asn"),
        tag.map(|t| format!(", ({t})")).unwrap_or_default()
    )
}

pub fn format_response(probe: &Value, text: &str) -> String {
    format!("{} : {text}", format_probe_location(probe))
}

pub fn format_api_error(error: &Value) -> String {
    let s = |k: &str| {
        error
            .get(k)
            .map(common::js_display)
            .unwrap_or_else(|| "undefined".into())
    };
    let mut out = format!("{} {}.", s("type"), s("message"));
    if let Some(params) = error.get("params").and_then(Value::as_object) {
        for (k, v) in params {
            out += &format!("\n{k}: {}", common::js_display(v));
        }
    }
    out
}

pub fn format_too_many_requests(has_token: bool) -> String {
    if has_token {
        format!(
            "You have run out of credits. Get higher limits by sponsoring us or hosting probes. Learn more at {CREDITS_LINK}."
        )
    } else {
        format!(
            "You have run out of credits. Get higher limits by creating an account. Sign up at {CREDITS_LINK}."
        )
    }
}

/// Target host of ping/dns: the type's own `hostname` field, else the common column (monitors
/// saved before the field existed).
fn target_host(m: &Monitor) -> anyhow::Result<&str> {
    match cfg_str(&m.config, "hostname").map(str::trim) {
        Some(h) if !h.is_empty() => Ok(h),
        _ => common::hostname(m),
    }
}

/// Port from the type's own `port` field, else the common column.
fn target_port(m: &Monitor) -> Option<i64> {
    cfg_num(&m.config, "port")
        .map(|p| p as i64)
        .or(m.port.map(i64::from))
}

fn ip_version(m: &Monitor, opts: &mut Map<String, Value>) {
    match cfg_str(&m.config, "ipFamily") {
        Some("ipv4") => opts.insert("ipVersion".into(), json!(4)),
        Some("ipv6") => opts.insert("ipVersion".into(), json!(6)),
        _ => None,
    };
}

fn base(kind: &str, target: &str, m: &Monitor, measurement: Map<String, Value>) -> Value {
    json!({
        "type": kind,
        "target": target,
        "inProgressUpdates": false,
        "limit": 1,
        "locations": [{ "magic": cfg_str(&m.config, "location").unwrap_or("world") }],
        "measurementOptions": measurement,
    })
}

pub fn ping_options(m: &Monitor) -> anyhow::Result<Value> {
    let cfg = &m.config;
    // the form keeps one `protocol` key for all subtypes; a value left from another one means the default
    let protocol = match cfg_str(cfg, "protocol") {
        Some("TCP") => "TCP",
        _ => "ICMP",
    };
    let mut o = Map::new();
    o.insert(
        "packets".into(),
        json!(cfg_num(cfg, "ping_count").map_or(3, |v| v as i64)),
    );
    o.insert("protocol".into(), json!(protocol));
    if protocol == "TCP"
        && let Some(p) = target_port(m)
    {
        o.insert("port".into(), json!(p));
    }
    ip_version(m, &mut o);
    Ok(base("ping", target_host(m)?, m, o))
}

/// `auth_header` is computed by the caller (oauth needs I/O).
pub fn http_options(m: &Monitor, auth_header: Option<String>) -> anyhow::Result<(Value, String)> {
    let cfg = &m.config;
    let raw_url = cfg_str(cfg, "url").or(m.url.as_deref()).unwrap_or("");
    let mut url = url::Url::parse(raw_url)?;
    let protocol = if cfg_str(cfg, "protocol") == Some("HTTP2") {
        "HTTP2".to_string()
    } else {
        url.scheme().to_uppercase()
    };
    let mut headers = Map::new();
    if let Some(a) = auth_header {
        headers.insert("Authorization".into(), json!(a));
    }
    if let Some(h) = cfg_str(cfg, "headers") {
        let custom: Map<String, Value> = serde_json::from_str(h)?;
        headers.extend(custom);
    }
    if cfg_bool(cfg, "cacheBust") {
        url.query_pairs_mut().append_pair(
            "ruptime_cachebuster",
            &format!("{:x}", rand::random::<u64>()),
        );
    }
    let host = url.host_str().unwrap_or("").to_string();
    let mut request = Map::new();
    request.insert("host".into(), json!(host));
    request.insert("path".into(), json!(url.path()));
    if let Some(q) = url.query().filter(|q| !q.is_empty()) {
        request.insert("query".into(), json!(q));
    }
    request.insert(
        "method".into(),
        json!(cfg_str(cfg, "method").unwrap_or("GET")),
    );
    request.insert("headers".into(), Value::Object(headers));
    let mut o = Map::new();
    o.insert("request".into(), Value::Object(request));
    if let Some(p) = url.port() {
        o.insert("port".into(), json!(p));
    }
    o.insert("protocol".into(), json!(protocol));
    ip_version(m, &mut o);
    if let Some(r) = cfg_str(cfg, "dns_resolve_server") {
        o.insert("resolver".into(), json!(r));
    }
    Ok((base("http", &host, m, o), protocol))
}

pub fn dns_options(m: &Monitor) -> anyhow::Result<Value> {
    let cfg = &m.config;
    let mut o = Map::new();
    o.insert(
        "query".into(),
        json!({ "type": cfg_str(cfg, "dns_resolve_type").unwrap_or("A") }),
    );
    o.insert("port".into(), json!(target_port(m).unwrap_or(53)));
    let protocol = match cfg_str(cfg, "protocol") {
        Some("TCP") => "TCP",
        _ => "UDP",
    };
    o.insert("protocol".into(), json!(protocol));
    ip_version(m, &mut o);
    if let Some(r) = cfg_str(cfg, "dns_resolve_server") {
        o.insert("resolver".into(), json!(r));
    }
    Ok(base("dns", target_host(m)?, m, o))
}

fn first_result(measurement: &Value) -> anyhow::Result<(&Value, &Value)> {
    let r = measurement
        .pointer("/results/0")
        .ok_or_else(|| anyhow::anyhow!("Globalping measurement has no results"))?;
    Ok((&r["probe"], &r["result"]))
}

fn failed(probe: &Value, result: &Value) -> anyhow::Error {
    anyhow::anyhow!(format_response(
        probe,
        &format!("Failed: {}", common::js_display(&result["rawOutput"]))
    ))
}

pub fn process_ping(measurement: &Value) -> anyhow::Result<CheckResult> {
    let (probe, result) = first_result(measurement)?;
    let no_timings = result["timings"].as_array().is_none_or(Vec::is_empty);
    if result["status"] == "failed" || no_timings {
        return Err(failed(probe, result));
    }
    let ping = result
        .pointer("/stats/avg")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    Ok(CheckResult::up(format_response(probe, "OK"), Some(ping)))
}

fn tls_info(
    m: &Monitor,
    protocol: &str,
    probe: &Value,
    tls: &Value,
    now: DateTime<Utc>,
) -> anyhow::Result<Option<TlsInfo>> {
    if !tls.is_object() {
        return Ok(None);
    }
    let authorized = tls["authorized"].as_bool().unwrap_or(false);
    if !m.ignore_tls && protocol == "HTTPS" && !authorized {
        anyhow::bail!(format_response(
            probe,
            &format!(
                "TLS certificate is not authorized: {}",
                common::js_display(&tls["error"])
            )
        ));
    }
    let valid_to = tls["expiresAt"]
        .as_str()
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc));
    let name = |v: &Value| {
        v.get("CN")
            .map(common::js_display)
            .or_else(|| (!v.is_null()).then(|| common::js_display(v)))
    };
    let time = |v: &Value| {
        v.as_str()
            .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
            .map(|d| d.with_timezone(&Utc))
    };
    // the API reports the leaf only
    let leaf = CertInfo {
        subject: name(&tls["subject"]),
        issuer: name(&tls["issuer"]),
        valid_from: time(&tls["createdAt"]),
        valid_to,
        days_remaining: valid_to
            .map(|t| ((t - now).num_milliseconds() as f64 / 86_400_000.0).round() as i64),
        fingerprint256: tls["fingerprint256"].as_str().map(String::from),
        cert_type: "server".into(),
        subject_alt_names: tls["subject"]["alt"]
            .as_str()
            .map(|alt| {
                alt.split(", ")
                    .map(|n| n.replace("DNS:", "").replace("IP Address:", ""))
                    .collect()
            })
            .unwrap_or_default(),
    };
    Ok(Some(TlsInfo {
        valid: authorized,
        valid_to,
        days_remaining: leaf.days_remaining,
        subject: leaf.subject.clone(),
        issuer: leaf.issuer.clone(),
        fingerprint256: leaf.fingerprint256.clone(),
        chain: vec![leaf],
    }))
}

pub async fn process_http(
    m: &Monitor,
    protocol: &str,
    measurement: &Value,
    now: DateTime<Utc>,
) -> anyhow::Result<CheckResult> {
    let cfg = &m.config;
    let (probe, result) = first_result(measurement)?;
    if result["status"] == "failed" {
        return Err(failed(probe, result));
    }
    let ping = result
        .pointer("/timings/total")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    let code = result["statusCode"].as_i64().unwrap_or(0);
    let raw = common::js_display(&result["rawOutput"]);
    if !common::check_status_code(code, &m.accepted_statuscodes) {
        anyhow::bail!(format_response(
            probe,
            &format!("Status code {code} not accepted. Output: {raw}")
        ));
    }
    let status_msg = format_response(
        probe,
        &format!("{code} - {}", common::js_display(&result["statusCodeName"])),
    );
    // "Check for" decides when it is stored (upstream's form clears the other values when it changes); configs
    // without it (API-created) keep upstream's server behaviour: run whatever is set.
    let check = cfg.get("responsecheck").and_then(Value::as_str);
    let wants = |kind: &str| check.is_none_or(|c| c == kind);
    if let Some(keyword) = cfg_str(cfg, "keyword").filter(|_| wants("keyword")) {
        let msg =
            crate::keyword::evaluate(&status_msg, &raw, keyword, cfg_bool(cfg, "invertKeyword"))
                .map_err(anyhow::Error::msg)?;
        return Ok(CheckResult::up(msg, Some(ping)));
    }
    if wants("json-query")
        && cfg
            .get("expectedValue")
            .is_some_and(|v| !v.is_null() && v != "")
    {
        let msg = json_query::check_query(Value::String(raw), cfg)
            .await
            .map_err(|e| {
                let text = e.to_string();
                // only the pass/fail verdict is prefixed with the probe, as upstream
                if text.starts_with("JSON query does not pass") {
                    anyhow::anyhow!(format_response(probe, &text))
                } else {
                    e
                }
            })?;
        return Ok(CheckResult::up(format_response(probe, &msg), Some(ping)));
    }
    let tls = tls_info(m, protocol, probe, &result["tls"], now)?;
    Ok(CheckResult {
        tls,
        ..CheckResult::up(format_response(probe, "OK"), Some(ping))
    })
}

/// `last_result` is the previous `dns_last_result` (`CheckContext.state`).
pub fn process_dns(
    m: &Monitor,
    measurement: &Value,
    last_result: Option<&str>,
) -> anyhow::Result<CheckResult> {
    let cfg = &m.config;
    let (probe, result) = first_result(measurement)?;
    if result["status"] == "failed" {
        return Err(failed(probe, result));
    }
    let values: Vec<String> = result["answers"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|ans| common::js_display(&ans["value"]))
                .collect()
        })
        .unwrap_or_default();
    let mut msg = values.join(" | ");
    let matched = match cfg_str(cfg, "keyword") {
        Some(k) => {
            let re = regex::RegexBuilder::new(k).case_insensitive(true).build()?;
            values.iter().any(|v| re.is_match(v))
        }
        None => true,
    };
    // upstream writes dns_last_result when it changed, before the match verdict
    let state = (last_result != Some(msg.as_str())).then(|| Value::String(msg.clone()));
    let ping = result
        .pointer("/timings/total")
        .and_then(Value::as_f64)
        .unwrap_or(0.0);
    if msg.is_empty() {
        msg = format!(
            "No records found. {}",
            common::js_display(&result["statusCodeName"])
        );
    }
    if !matched {
        anyhow::bail!(format_response(probe, &format!("No record matched. {msg}")));
    }
    Ok(CheckResult {
        state,
        ..CheckResult::up(format_response(probe, &msg), Some(ping))
    })
}

async fn create(
    http: &reqwest::Client,
    api: &str,
    token: Option<&str>,
    opts: &Value,
) -> anyhow::Result<String> {
    let send = || {
        let mut req = http
            .post(format!("{api}/measurements"))
            .header("User-Agent", common::USER_AGENT)
            .json(opts);
        if let Some(t) = token {
            req = req.bearer_auth(t);
        }
        req.send()
    };
    let mut res = send().await?;
    if res.status() == 500 {
        res = send().await?;
    }
    let status = res.status();
    let body: Value = res.json().await.unwrap_or(Value::Null);
    if status == 429 {
        anyhow::bail!(
            "Failed to create measurement: {}",
            format_too_many_requests(token.is_some())
        );
    }
    if !status.is_success() {
        anyhow::bail!(
            "Failed to create measurement: {}",
            format_api_error(&body["error"])
        );
    }
    body["id"]
        .as_str()
        .map(String::from)
        .ok_or_else(|| anyhow::anyhow!("Failed to create measurement: no id"))
}

async fn await_measurement(
    http: &reqwest::Client,
    api: &str,
    token: Option<&str>,
    id: &str,
) -> anyhow::Result<Value> {
    loop {
        let mut req = http
            .get(format!("{api}/measurements/{id}"))
            .header("User-Agent", common::USER_AGENT);
        if let Some(t) = token {
            req = req.bearer_auth(t);
        }
        let res = req.send().await?;
        let ok = res.status().is_success();
        let body: Value = res.json().await.unwrap_or(Value::Null);
        if !ok {
            anyhow::bail!(
                "Failed to fetch measurement ({id}): {}",
                format_api_error(&body["error"])
            );
        }
        if body["status"] != "in-progress" {
            return Ok(body);
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

#[async_trait]
impl MonitorType for Globalping {
    fn id(&self) -> &'static str {
        "globalping"
    }
    fn name(&self) -> &'static str {
        "Globalping"
    }
    fn common(&self) -> &'static [&'static str] {
        // url/hostname/port depend on the subtype, so they are fields of this type (below) and
        // the common columns are only read for monitors saved before that
        &[]
    }
    fn fields(&self) -> Vec<Field> {
        let dns_types: Vec<(&str, &str)> = [
            "A", "AAAA", "ANY", "CNAME", "DNSKEY", "DS", "HTTPS", "MX", "NS", "NSEC", "PTR",
            "RRSIG", "SOA", "SRV", "SVCB", "TXT",
        ]
        .iter()
        .map(|t| (*t, *t))
        .collect();
        let mut f = vec![
            Field::select("subtype", "Monitor Subtype", &[("ping", "Ping"), ("http", "HTTP(s)"), ("dns", "DNS")])
                .required()
                .default_value("ping"),
            Field::text("hostname", "Hostname")
                .required()
                .help("The public IP or hostname of the target")
                .show_when("subtype", &["ping", "dns"]),
            Field::url("url", "URL")
                .required()
                .help("The public IP or hostname of the target")
                .show_when("subtype", &["http"]),
            Field::number("port", "Port")
                .help("ping: used with the TCP protocol (default 80); dns: resolver port (default 53)")
                .show_when("subtype", &["ping", "dns"]),
            Field::text("location", "Location")
                .required()
                .default_value("world")
                .help("Probe location, e.g. a country, city, ASN or cloud region; combine filters with +, e.g. amazon+germany."),
            common::ip_family_field(),
            // one key, offered per subtype as upstream
            Field::select("protocol", "Protocol", &[("ICMP", "ICMP"), ("TCP", "TCP")])
                .required()
                .default_value("ICMP")
                .show_when("subtype", &["ping"]),
            Field::select("protocol", "Protocol", &[("", "Auto Select"), ("HTTP2", "HTTP2")])
                .show_when("subtype", &["http"]),
            Field::select("protocol", "Protocol", &[("UDP", "UDP"), ("TCP", "TCP")])
                .required()
                .show_when("subtype", &["dns"]),
            Field::number("ping_count", "Max Packets").default_value(3).show_when("subtype", &["ping"]),
            Field::text("dns_resolve_server", "Resolver Server(s)").show_when("subtype", &["http", "dns"]),
            Field::select("dns_resolve_type", "Resource Record Type", &dns_types).default_value("A").show_when("subtype", &["dns"]),
            // one key, two variants: the DNS record match and the HTTP keyword
            Field::text("keyword", "Record value match")
                .help("Enter a regex to match the record value")
                .show_when("subtype", &["dns"]),
            Field::select("method", "Method", &[("HEAD", "HEAD"), ("GET", "GET"), ("OPTIONS", "OPTIONS")])
                .default_value("GET")
                .show_when("subtype", &["http"]),
            common::headers_field().show_when("subtype", &["http"]),
            Field::bool("cacheBust", "Cache Buster").default_value(false).show_when("subtype", &["http"]),
            // form-only like upstream: the check runs the keyword / JSON query whenever those are set
            Field::select("responsecheck", "Check for", &[("", "None"), ("keyword", "Keyword"), ("json-query", "Json Query Expression")])
                .default_value("")
                .show_when("subtype", &["http"]),
            Field::text("keyword", "Keyword")
                .help("Search keyword in plain HTML or JSON response. The search is case-sensitive.")
                .show_when("responsecheck", &["keyword"])
                .and_when("subtype", &["http"]),
            Field::bool("invertKeyword", "Invert Keyword")
                .default_value(false)
                .help("Look for the keyword to be absent rather than present.")
                .show_when("responsecheck", &["keyword"])
                .and_when("subtype", &["http"]),
        ];
        f.extend(json_query::json_query_fields().into_iter().map(|mut x| {
            x.required = false;
            x.show_when("responsecheck", &["json-query"])
                .and_when("subtype", &["http"])
        }));
        // upstream nests the auth block in `subtype === 'http'`
        f.extend(
            common::auth_fields(&[
                ("", "None"),
                ("basic", "HTTP Basic Auth"),
                ("bearer", "Bearer Token"),
                ("oauth2-cc", "OAuth2: Client Credentials"),
            ])
            .into_iter()
            .map(|x| match x.show_when {
                Some(_) => x.and_when("subtype", &["http"]),
                None => x.show_when("subtype", &["http"]),
            }),
        );
        f
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let m = &ctx.monitor;
        let token = cfg_str(&ctx.settings, "globalpingApiToken");
        let subtype = cfg_str(&m.config, "subtype").unwrap_or("ping");
        let (opts, protocol) = match subtype {
            "http" => http_options(m, common::auth_header(&ctx.http, m).await?)?,
            "dns" => (dns_options(m)?, String::new()),
            _ => (ping_options(m)?, String::new()),
        };
        // one absolute deadline over creation, polling and body reads
        let timeout = common::timeout(m);
        let measurement = tokio::time::timeout(timeout, async {
            let id = create(&ctx.http, API, token, &opts).await?;
            await_measurement(&ctx.http, API, token, &id).await
        })
        .await
        .map_err(|_| {
            anyhow::anyhow!(
                "Globalping measurement timed out after {}s",
                timeout.as_secs_f64()
            )
        })??;
        match subtype {
            "http" => process_http(m, &protocol, &measurement, ctx.now).await,
            "dns" => process_dns(m, &measurement, ctx.state.as_ref().and_then(Value::as_str)),
            _ => process_ping(&measurement),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::ctx;

    fn probe() -> Value {
        json!({"continent": "NA", "country": "US", "state": "VA", "city": "Ashburn", "asn": 14618,
               "network": "Amazon.com", "tags": ["aws-us-east-1", "aws", "datacenter-network"]})
    }

    fn monitor(cfg: Value) -> Monitor {
        ctx("globalping", "", cfg).monitor
    }

    // Ported from upstream test/backend-test/test-globalping.js
    #[test]
    fn helpers() {
        assert_eq!(
            format_probe_location(&probe()),
            "Ashburn (VA), US, NA, Amazon.com (AS14618), (aws-us-east-1)"
        );
        let london = json!({"city": "London", "state": null, "country": "GB", "continent": "EU",
                            "network": "Example Network", "asn": 12345, "tags": []});
        assert_eq!(
            format_probe_location(&london),
            "London, GB, EU, Example Network (AS12345)"
        );
        assert_eq!(
            format_response(&london, "Test message"),
            "London, GB, EU, Example Network (AS12345) : Test message"
        );
        let err = json!({"type": "validation_error", "message": "Invalid request", "params": {"field": "target", "value": "invalid"}});
        assert_eq!(
            format_api_error(&err),
            "validation_error Invalid request.\nfield: target\nvalue: invalid"
        );
        assert_eq!(
            format_api_error(&json!({"type": "internal_error", "message": "Server error"})),
            "internal_error Server error."
        );
        assert!(format_too_many_requests(true).contains("sponsoring us or hosting probes"));
        assert!(format_too_many_requests(false).contains("creating an account"));
    }

    #[test]
    fn ping_measurement() {
        let mut m = monitor(
            json!({"location": "North America", "ping_count": 3, "protocol": "ICMP", "ipFamily": "ipv4"}),
        );
        m.hostname = Some("example.com".into());
        assert_eq!(
            ping_options(&m).unwrap(),
            json!({"type": "ping", "target": "example.com", "inProgressUpdates": false, "limit": 1,
                   "locations": [{"magic": "North America"}],
                   "measurementOptions": {"packets": 3, "protocol": "ICMP", "ipVersion": 4}})
        );
        let ok = json!({"results": [{"probe": probe(), "result": {"status": "finished", "timings": [{"rtt": 2.07}], "stats": {"avg": 2.169}}}]});
        let r = process_ping(&ok).unwrap();
        assert_eq!(
            r.msg,
            "Ashburn (VA), US, NA, Amazon.com (AS14618), (aws-us-east-1) : OK"
        );
        assert_eq!(r.ping, Some(2.169));
        let bad = json!({"results": [{"probe": probe(), "result": {"status": "failed", "rawOutput": "Host unreachable"}}]});
        assert_eq!(
            process_ping(&bad).unwrap_err().to_string(),
            "Ashburn (VA), US, NA, Amazon.com (AS14618), (aws-us-east-1) : Failed: Host unreachable"
        );
    }

    #[test]
    fn http_measurement_options() {
        let mut m = monitor(
            json!({"location": "North America", "method": "GET", "headers": "{\"Test-Header\": \"Test-Value\"}",
                                   "ipFamily": "ipv4", "dns_resolve_server": "8.8.8.8"}),
        );
        m.url = Some("https://example.com:444/api/test?test=1".into());
        let (opts, protocol) = http_options(
            &m,
            Some(common::basic_auth(Some("username"), Some("password"))),
        )
        .unwrap();
        assert_eq!(protocol, "HTTPS");
        assert_eq!(
            opts["measurementOptions"],
            json!({"request": {"host": "example.com", "path": "/api/test", "query": "test=1", "method": "GET",
                               "headers": {"Authorization": common::basic_auth(Some("username"), Some("password")), "Test-Header": "Test-Value"}},
                   "port": 444, "protocol": "HTTPS", "ipVersion": 4, "resolver": "8.8.8.8"})
        );
    }

    #[tokio::test]
    async fn http_results() {
        let mut m = monitor(json!({}));
        m.accepted_statuscodes = vec!["200-299".into(), "300-399".into()];
        let probe = json!({"continent": "NA", "country": "US", "state": "NY", "city": "New York", "asn": 49683,
                           "network": "MASSIVEGRID", "tags": ["datacenter-network", "u-gbzret4d"]});
        let measurement = |code: i64, raw: &str| {
            json!({"results": [{"probe": probe, "result": {"status": "finished", "statusCode": code,
                   "statusCodeName": "Moved Permanently", "rawOutput": raw, "timings": {"total": 1440}}}]})
        };
        let r = process_http(&m, "HTTPS", &measurement(301, "x"), Utc::now())
            .await
            .unwrap();
        assert_eq!(r.msg, "New York (NY), US, NA, MASSIVEGRID (AS49683) : OK");
        assert_eq!(r.ping, Some(1440.0));
        let err = process_http(&m, "HTTPS", &measurement(500, "boom"), Utc::now())
            .await
            .unwrap_err();
        assert_eq!(
            err.to_string(),
            "New York (NY), US, NA, MASSIVEGRID (AS49683) : Status code 500 not accepted. Output: boom"
        );

        m.config = json!({"keyword": "Location"}).as_object().cloned().unwrap();
        let r = process_http(
            &m,
            "HTTPS",
            &measurement(301, "HTTP/1.1 301\nLocation: x"),
            Utc::now(),
        )
        .await
        .unwrap();
        assert_eq!(
            r.msg,
            "New York (NY), US, NA, MASSIVEGRID (AS49683) : 301 - Moved Permanently, keyword is found"
        );
    }

    #[tokio::test]
    async fn http_keyword_is_searched_in_the_raw_output() {
        let mut m = monitor(json!({"keyword": "\"a\" : 1"}));
        m.accepted_statuscodes = vec!["200-299".into()];
        let measurement = json!({"results": [{"probe": probe(), "result": {"status": "finished", "statusCode": 200,
            "statusCodeName": "OK", "rawOutput": "{ \"a\" : 1 }", "timings": {"total": 5}}}]});
        let r = process_http(&m, "HTTPS", &measurement, Utc::now())
            .await
            .unwrap();
        assert!(r.msg.ends_with("200 - OK, keyword is found"), "{}", r.msg);
    }

    #[tokio::test]
    async fn http_check_for_none_skips_a_hidden_keyword() {
        let mut m = monitor(json!({"keyword": "absent", "responsecheck": ""}));
        m.accepted_statuscodes = vec!["200-299".into()];
        let measurement = json!({"results": [{"probe": probe(), "result": {"status": "finished", "statusCode": 200,
            "statusCodeName": "OK", "rawOutput": "body", "timings": {"total": 5}}}]});
        let r = process_http(&m, "HTTPS", &measurement, Utc::now())
            .await
            .unwrap();
        assert!(!r.msg.contains("keyword"), "{}", r.msg);
        m.config.insert("responsecheck".into(), json!("keyword"));
        assert!(
            process_http(&m, "HTTPS", &measurement, Utc::now())
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn http_tls_info() {
        let mut m = monitor(json!({}));
        m.accepted_statuscodes = vec!["200-299".into()];
        let measurement = json!({"results": [{"probe": probe(), "result": {"status": "finished", "statusCode": 200,
            "statusCodeName": "OK", "rawOutput": "", "timings": {"total": 5},
            "tls": {"authorized": true, "createdAt": "2026-01-01T00:00:00.000Z", "expiresAt": "2036-01-01T00:00:00.000Z",
                    "subject": {"CN": "example.com", "alt": "DNS:example.com, DNS:www.example.com"},
                    "issuer": {"CN": "Test CA"}, "fingerprint256": "AA:BB"}}}]});
        let tls = process_http(&m, "HTTPS", &measurement, Utc::now())
            .await
            .unwrap()
            .tls
            .unwrap();
        assert!(tls.valid);
        assert_eq!(tls.fingerprint256.as_deref(), Some("AA:BB"));
        assert_eq!(tls.chain.len(), 1);
        assert_eq!(
            tls.chain[0].subject_alt_names,
            ["example.com", "www.example.com"]
        );
        assert!(tls.chain[0].valid_from.is_some());
    }

    #[test]
    fn target_fields_with_fallback_to_the_common_columns() {
        // new monitors: the type's own fields
        let m = monitor(json!({"hostname": "example.org", "port": 5353, "protocol": "TCP"}));
        let dns = dns_options(&m).unwrap();
        assert_eq!(dns["target"], "example.org");
        assert_eq!(dns["measurementOptions"]["port"], 5353);
        assert_eq!(dns["measurementOptions"]["protocol"], "TCP");
        let ping = ping_options(&m).unwrap();
        assert_eq!(ping["target"], "example.org");
        assert_eq!(ping["measurementOptions"]["port"], 5353);
        let m = monitor(json!({"url": "http://example.org/x"}));
        let (http, protocol) = http_options(&m, None).unwrap();
        assert_eq!(http["target"], "example.org");
        assert_eq!(protocol, "HTTP");

        // monitors saved before: the common columns
        let mut m = monitor(json!({"protocol": "UDP"}));
        m.hostname = Some("old.example".into());
        m.port = Some(54);
        let dns = dns_options(&m).unwrap();
        assert_eq!(dns["target"], "old.example");
        assert_eq!(dns["measurementOptions"]["port"], 54);
        // a protocol left over from another subtype falls back to the subtype's default
        assert_eq!(
            ping_options(&m).unwrap()["measurementOptions"]["protocol"],
            "ICMP"
        );
        assert!(ping_options(&monitor(json!({}))).is_err());
    }

    #[test]
    fn form_fields_depend_on_the_subtype() {
        assert!(Globalping.common().is_empty());
        let fields = Globalping.fields();
        let shown_for = |key: &str| -> Vec<Vec<String>> {
            fields
                .iter()
                .filter(|f| f.key == key)
                .map(|f| {
                    f.show_when
                        .as_ref()
                        .map(|c| c.values.clone())
                        .unwrap_or_default()
                })
                .collect()
        };
        assert_eq!(shown_for("hostname"), [["ping", "dns"]]);
        assert_eq!(shown_for("url"), [["http"]]);
        assert_eq!(shown_for("protocol"), [["ping"], ["http"], ["dns"]]);
        assert_eq!(shown_for("authMethod"), [["http"]]);
        assert_eq!(shown_for("responsecheck"), [["http"]]);
        // keyword: DNS record match, or the HTTP keyword when "Check for" is Keyword
        assert_eq!(shown_for("keyword"), [["dns"], ["keyword"]]);
        let and_when = |key: &str| -> Vec<Vec<(String, Vec<String>)>> {
            fields
                .iter()
                .filter(|f| f.key == key)
                .map(|f| {
                    f.and_when
                        .iter()
                        .map(|c| (c.key.clone(), c.values.clone()))
                        .collect()
                })
                .collect()
        };
        let http = ("subtype".to_string(), vec!["http".to_string()]);
        assert_eq!(and_when("keyword"), [vec![], vec![http.clone()]]);
        assert_eq!(shown_for("invertKeyword"), [["keyword"]]);
        assert_eq!(and_when("expectedValue"), [vec![http]]);
        assert_eq!(shown_for("expectedValue"), [["json-query"]]);
        let user = fields.iter().find(|f| f.key == "basic_auth_user").unwrap();
        assert_eq!(shown_for("basic_auth_user"), [["basic", "ntlm"]]);
        assert_eq!(user.and_when[0].key, "subtype");
        assert_eq!(user.and_when[0].values, ["http"]);
        let method = fields.iter().find(|f| f.key == "method").unwrap();
        let json = serde_json::to_value(method).unwrap();
        let options: Vec<&str> = json["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|o| o["value"].as_str().unwrap())
            .collect();
        assert_eq!(options, ["HEAD", "GET", "OPTIONS"]);
    }

    #[test]
    fn dns_results() {
        let m = monitor(json!({"keyword": "^93\\."}));
        let measurement = json!({"results": [{"probe": probe(), "result": {"status": "finished",
            "answers": [{"value": "93.184.216.34"}], "timings": {"total": 25}}}]});
        let r = process_dns(&m, &measurement, None).unwrap();
        assert_eq!(
            r.msg,
            "Ashburn (VA), US, NA, Amazon.com (AS14618), (aws-us-east-1) : 93.184.216.34"
        );
        // dns_last_result is stored when it changed
        assert_eq!(r.state, Some(json!("93.184.216.34")));
        let r = process_dns(&m, &measurement, Some("93.184.216.34")).unwrap();
        assert_eq!(r.state, None);
        let m = monitor(json!({"keyword": "^1\\."}));
        let err = process_dns(&m, &measurement, None).unwrap_err();
        assert_eq!(
            err.to_string(),
            "Ashburn (VA), US, NA, Amazon.com (AS14618), (aws-us-east-1) : No record matched. 93.184.216.34"
        );
    }

    #[tokio::test]
    async fn api_calls() {
        use crate::http::tests::{response, serve};
        use std::sync::atomic::{AtomicUsize, Ordering};
        let http = reqwest::Client::new();
        let opts = json!({});

        // a 500 is retried once
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let seen = calls.clone();
        let api = serve(move |_| {
            if seen.fetch_add(1, Ordering::SeqCst) == 0 {
                response("500 Internal Server Error", "{}")
            } else {
                response("202 Accepted", r#"{"id":"abc"}"#)
            }
        })
        .await;
        assert_eq!(create(&http, &api, None, &opts).await.unwrap(), "abc");
        assert_eq!(calls.load(Ordering::SeqCst), 2);

        let api = serve(|_| response("429 Too Many Requests", "{}")).await;
        let err = create(&http, &api, None, &opts)
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            format!(
                "Failed to create measurement: {}",
                format_too_many_requests(false)
            )
        );

        let body = r#"{"error":{"type":"validation_error","message":"Invalid target","params":{"target":"example.com"}}}"#;
        let api = serve(move |_| response("400 Bad Request", body)).await;
        let err = create(&http, &api, None, &opts)
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            "Failed to create measurement: validation_error Invalid target.\ntarget: example.com"
        );

        let api = serve(|_| response("200 OK", r#"{"status":"finished","results":[]}"#)).await;
        let m = await_measurement(&http, &api, None, "abc").await.unwrap();
        assert_eq!(m["status"], "finished");
        let api = serve(move |_| response("404 Not Found", body)).await;
        let err = await_measurement(&http, &api, None, "abc")
            .await
            .unwrap_err()
            .to_string();
        assert!(
            err.starts_with("Failed to fetch measurement (abc): validation_error Invalid target."),
            "{err}"
        );
    }
}
