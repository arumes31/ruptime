//! Monitor type `dns`. Upstream: `server/monitor-types/dns.js` (node `dns.Resolver`), here via
//! hickory-resolver against the configured resolver servers.
//!
//! Gaps: upstream stores the message in `monitor.dns_last_result` (no DB handle here; the
//! heartbeat message carries the same text). Conditions run per record upstream ("any record
//! matches"); the engine evaluates one `vars` map, so `vars.record` is the first record.
use std::net::IpAddr;
use std::time::{Duration, Instant};

use hickory_resolver::Resolver;
use hickory_resolver::config::{NameServerConfig, ResolveHosts, ResolverConfig};
use hickory_resolver::net::runtime::TokioRuntimeProvider;
use hickory_resolver::proto::rr::{RData, RecordType};
use kuma_plugin::async_trait::async_trait;
use kuma_plugin::kuma_core::{ConditionVariable, Field};
use kuma_plugin::{CheckContext, CheckResult, MonitorType};
use serde_json::Value;

use crate::common::{self, cfg_str};

pub struct Dns;

pub const RECORD_TYPES: &[&str] = &[
    "A", "AAAA", "CAA", "CNAME", "MX", "NS", "PTR", "SOA", "SRV", "TXT",
];

pub const STRING_OPERATORS: &[&str] = &[
    "equals",
    "not_equals",
    "contains",
    "not_contains",
    "starts_with",
    "not_starts_with",
    "ends_with",
    "not_ends_with",
];

/// Comma-separated resolver list -> IPs; hostnames are resolved (A and AAAA), invalid ones skipped.
pub async fn resolver_servers(raw: &str) -> anyhow::Result<Vec<IpAddr>> {
    let compact: String = raw.chars().filter(|c| !c.is_whitespace()).collect();
    let entries: Vec<&str> = compact.split(',').filter(|e| !e.is_empty()).collect();
    if entries.is_empty() {
        anyhow::bail!(
            "No Resolver Servers specified. Please specify at least one resolver server like 1.1.1.1 or a hostname"
        );
    }
    let mut ips = vec![];
    for e in entries {
        match e.parse::<IpAddr>() {
            Ok(ip) => ips.push(ip),
            Err(_) => match tokio::net::lookup_host((e, 53)).await {
                Ok(addrs) => ips.extend(addrs.map(|a| a.ip())),
                Err(_) => tracing::error!("Invalid resolver server {e}"),
            },
        }
    }
    if ips.is_empty() {
        anyhow::bail!(
            "None of the configured resolver servers could be resolved to an IP address. Please provide a comma-separated list of valid resolver hostnames or IP addresses."
        );
    }
    Ok(ips)
}

fn name(n: &impl ToString) -> String {
    n.to_string().trim_end_matches('.').to_string()
}

/// (message, record values used for conditions).
pub fn format_records(rtype: &str, data: &[&RData]) -> (String, Vec<Value>) {
    let mut values = vec![];
    let joined = |items: Vec<String>| items.join(" | ");
    let msg = match rtype {
        "A" | "AAAA" | "PTR" | "TXT" => {
            let items: Vec<String> = data
                .iter()
                .filter_map(|d| match d {
                    RData::A(a) => Some(a.0.to_string()),
                    RData::AAAA(a) => Some(a.0.to_string()),
                    RData::PTR(p) => Some(name(&p.0)),
                    // node returns TXT chunks as an array; joining shows them comma-separated
                    RData::TXT(t) => Some(
                        t.txt_data
                            .iter()
                            .map(|c| String::from_utf8_lossy(c).into_owned())
                            .collect::<Vec<_>>()
                            .join(","),
                    ),
                    _ => None,
                })
                .collect();
            values = items.iter().cloned().map(Value::String).collect();
            format!("Records: {}", joined(items))
        }
        "CNAME" => {
            let first = data.iter().find_map(|d| {
                if let RData::CNAME(c) = d {
                    Some(name(&c.0))
                } else {
                    None
                }
            });
            values.push(first.clone().map_or(Value::Null, Value::String));
            first.unwrap_or_default()
        }
        "CAA" => {
            let issues: Vec<Option<String>> = data
                .iter()
                .filter_map(|d| if let RData::CAA(c) = d { Some(c) } else { None })
                .map(|c| (c.tag == "issue").then(|| String::from_utf8_lossy(&c.value).into_owned()))
                .collect();
            values = issues
                .iter()
                .map(|i| i.clone().map_or(Value::Null, Value::String))
                .collect();
            format!(
                "Records: {}",
                joined(
                    issues
                        .into_iter()
                        .flatten()
                        .filter(|i| !i.is_empty())
                        .collect()
                )
            )
        }
        "MX" => joined(
            data.iter()
                .filter_map(|d| if let RData::MX(m) = d { Some(m) } else { None })
                .map(|m| {
                    values.push(Value::String(name(&m.exchange)));
                    format!(
                        "Hostname: {} - Priority: {}",
                        name(&m.exchange),
                        m.preference
                    )
                })
                .collect(),
        ),
        "NS" => {
            let items: Vec<String> = data
                .iter()
                .filter_map(|d| {
                    if let RData::NS(n) = d {
                        Some(name(&n.0))
                    } else {
                        None
                    }
                })
                .collect();
            values = items.iter().cloned().map(Value::String).collect();
            format!("Servers: {}", joined(items))
        }
        "SOA" => match data
            .iter()
            .find_map(|d| if let RData::SOA(s) = d { Some(s) } else { None })
        {
            Some(s) => {
                values.push(Value::String(name(&s.mname)));
                format!(
                    "NS-Name: {} | Hostmaster: {} | Serial: {} | Refresh: {} | Retry: {} | Expire: {} | MinTTL: {}",
                    name(&s.mname),
                    name(&s.rname),
                    s.serial,
                    s.refresh,
                    s.retry,
                    s.expire,
                    s.minimum
                )
            }
            None => String::new(),
        },
        "SRV" => joined(
            data.iter()
                .filter_map(|d| if let RData::SRV(s) = d { Some(s) } else { None })
                .map(|s| {
                    values.push(Value::String(name(&s.target)));
                    format!(
                        "Name: {} | Port: {} | Priority: {} | Weight: {}",
                        name(&s.target),
                        s.port,
                        s.priority,
                        s.weight
                    )
                })
                .collect(),
        ),
        _ => String::new(),
    };
    (msg, values)
}

async fn lookup(
    host: &str,
    servers: &[IpAddr],
    port: u16,
    rtype: &str,
    timeout: Duration,
) -> anyhow::Result<Vec<RData>> {
    let record_type: RecordType = rtype
        .parse()
        .map_err(|_| anyhow::anyhow!("Unsupported record type {rtype}"))?;
    let name_servers = servers
        .iter()
        .map(|ip| {
            let mut ns = NameServerConfig::udp_and_tcp(*ip);
            for c in &mut ns.connections {
                c.port = port;
            }
            ns
        })
        .collect();
    let mut builder = Resolver::builder_with_config(
        ResolverConfig::from_name_servers(name_servers),
        TokioRuntimeProvider::default(),
    );
    let opts = builder.options_mut();
    opts.cache_size = 0;
    opts.use_hosts_file = ResolveHosts::Never;
    opts.timeout = timeout;
    opts.attempts = 1;
    let resolver = builder.build()?;
    let lookup = if record_type == RecordType::PTR {
        let ip: IpAddr = host
            .parse()
            .map_err(|_| anyhow::anyhow!("getHostByAddr EINVAL {host}"))?;
        resolver
            .lookup(hickory_resolver::proto::rr::Name::from(ip), RecordType::PTR)
            .await
    } else {
        resolver.lookup(host, record_type).await
    }
    // node names the failed call like "queryMx"
    .map_err(|e| {
        let (first, rest) = rtype.split_at(rtype.chars().next().map_or(0, char::len_utf8));
        anyhow::anyhow!("query{first}{} {host}: {e}", rest.to_lowercase())
    })?;
    Ok(lookup.answers().iter().map(|r| r.data.clone()).collect())
}

#[async_trait]
impl MonitorType for Dns {
    fn id(&self) -> &'static str {
        "dns"
    }
    fn name(&self) -> &'static str {
        "DNS"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        let types: Vec<(&str, &str)> = RECORD_TYPES.iter().map(|t| (*t, *t)).collect();
        vec![
            Field::text("dns_resolve_server", "Resolver Server(s)")
                .required()
                .default_value("1.1.1.1")
                .help("Comma-separated list of resolver IPs or hostnames. Port defaults to 53."),
            Field::select("dns_resolve_type", "Resource Record Type", &types)
                .required()
                .default_value("A")
                .help("Select the RR type you want to monitor"),
        ]
    }
    fn supports_conditions(&self) -> bool {
        true
    }
    fn condition_variables(&self) -> Vec<ConditionVariable> {
        vec![ConditionVariable {
            id: "record".into(),
            operators: STRING_OPERATORS.iter().map(|s| s.to_string()).collect(),
        }]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let m = &ctx.monitor;
        let host = common::hostname(m)?;
        let rtype = cfg_str(&m.config, "dns_resolve_type").unwrap_or("A");
        let port = m
            .port
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p != 0)
            .unwrap_or(53);
        let start = Instant::now();
        let servers =
            resolver_servers(cfg_str(&m.config, "dns_resolve_server").unwrap_or("")).await?;
        let records = lookup(
            host,
            &servers,
            port,
            rtype,
            common::timeout(m).min(Duration::from_secs(10)),
        )
        .await?;
        let ping = common::elapsed_ms(start);
        let refs: Vec<&RData> = records.iter().collect();
        let (msg, values) = format_records(rtype, &refs);
        let mut result = CheckResult::up(msg, Some(ping));
        result.vars.insert(
            "record".into(),
            values.into_iter().next().unwrap_or(Value::Null),
        );
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::ctx;
    use hickory_resolver::proto::op::{Message, OpCode};
    use hickory_resolver::proto::rr::rdata::{A, MX, TXT};
    use hickory_resolver::proto::rr::{Name, Record};

    /// UDP DNS server answering every query with `answers` for the queried name.
    async fn dns_server(answers: Vec<RData>) -> u16 {
        let sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = sock.local_addr().unwrap().port();
        tokio::spawn(async move {
            let mut buf = [0u8; 512];
            while let Ok((n, peer)) = sock.recv_from(&mut buf).await {
                let Ok(req) = Message::from_vec(&buf[..n]) else {
                    continue;
                };
                let mut res = Message::response(req.metadata.id, OpCode::Query);
                if let Some(q) = req.queries.first() {
                    res.add_query(q.clone());
                    for a in &answers {
                        res.add_answer(Record::from_rdata(q.name().clone(), 60, a.clone()));
                    }
                }
                let _ = sock.send_to(&res.to_vec().unwrap(), peer).await;
            }
        });
        port
    }

    fn dns_ctx(port: u16, rtype: &str) -> CheckContext {
        let mut c = ctx(
            "dns",
            "",
            serde_json::json!({"dns_resolve_server": "127.0.0.1", "dns_resolve_type": rtype}),
        );
        c.monitor.hostname = Some("example.com".into());
        c.monitor.port = Some(i32::from(port));
        c
    }

    #[tokio::test]
    async fn a_records() {
        let port = dns_server(vec![
            RData::A(A::new(1, 2, 3, 4)),
            RData::A(A::new(5, 6, 7, 8)),
        ])
        .await;
        let r = Dns.check(&dns_ctx(port, "A")).await.unwrap();
        assert_eq!(r.msg, "Records: 1.2.3.4 | 5.6.7.8");
        assert_eq!(r.vars.get("record"), Some(&Value::String("1.2.3.4".into())));
    }

    #[tokio::test]
    async fn mx_records() {
        let mx = MX::new(10, Name::from_ascii("mail.example.com.").unwrap());
        let port = dns_server(vec![RData::MX(mx)]).await;
        let r = Dns.check(&dns_ctx(port, "MX")).await.unwrap();
        assert_eq!(r.msg, "Hostname: mail.example.com - Priority: 10");
    }

    #[test]
    #[expect(
        deprecated,
        reason = "hickory 0.26 has no non-deprecated TXT constructor yet"
    )]
    fn txt_chunks_join_with_commas() {
        let txt = RData::TXT(TXT::from_bytes(vec![b"a", b"b"]));
        let (msg, values) = format_records("TXT", &[&txt]);
        assert_eq!(msg, "Records: a,b");
        assert_eq!(values, vec![Value::String("a,b".into())]);
    }

    #[tokio::test]
    async fn resolver_list_validation() {
        let err = resolver_servers(" , ").await.unwrap_err().to_string();
        assert!(err.starts_with("No Resolver Servers specified"));
        assert_eq!(resolver_servers("1.1.1.1, ::1").await.unwrap().len(), 2);
    }
}
