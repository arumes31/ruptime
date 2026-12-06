//! Monitor type `dns`. Upstream: `server/monitor-types/dns.js` (node `dns.Resolver`): a direct
//! query to the configured resolver servers, built with hickory-proto.
//!
//! `dns_last_result` is returned as `CheckResult.state` when it changed; `vars.record` holds every
//! record so the engine can pass conditions when any record matches, as upstream.
use std::net::{IpAddr, SocketAddr};
use std::time::{Duration, Instant};

use hickory_resolver::proto::op::{Message, Query, ResponseCode};
use hickory_resolver::proto::rr::Name;
use hickory_resolver::proto::rr::{RData, RecordType};
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{ConditionVariable, Field};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use serde_json::Value;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UdpSocket};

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
            let mut items = vec![];
            for d in data {
                let item = match d {
                    RData::A(a) => a.0.to_string(),
                    RData::AAAA(a) => a.0.to_string(),
                    RData::PTR(p) => name(&p.0),
                    RData::TXT(t) => {
                        let chunks: Vec<String> = t
                            .txt_data
                            .iter()
                            .map(|c| String::from_utf8_lossy(c).into_owned())
                            .collect();
                        // conditions see each chunk on its own (upstream `dnsRes.flat()`)
                        values.extend(chunks.iter().cloned().map(Value::String));
                        // node returns TXT chunks as an array; joining shows them comma-separated
                        items.push(chunks.join(","));
                        continue;
                    }
                    _ => continue,
                };
                values.push(Value::String(item.clone()));
                items.push(item);
            }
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

/// Node's error code for a failed DNS answer, e.g. "queryMx ENOTFOUND example.com".
fn dns_error(rtype: &str, code: &str, host: &str) -> anyhow::Error {
    let (first, rest) = rtype.split_at(rtype.chars().next().map_or(0, char::len_utf8));
    anyhow::anyhow!("query{first}{} {code} {host}", rest.to_lowercase())
}

/// One query to one server: UDP, then TCP when the answer is truncated.
async fn query_server(server: SocketAddr, request: &[u8], id: u16) -> anyhow::Result<Message> {
    let sock = UdpSocket::bind(if server.is_ipv6() {
        "[::]:0"
    } else {
        "0.0.0.0:0"
    })
    .await?;
    sock.connect(server).await?;
    sock.send(request).await?;
    let mut buf = vec![0u8; 65535];
    let msg = loop {
        let n = sock.recv(&mut buf).await?;
        if let Ok(m) = Message::from_vec(&buf[..n])
            && m.metadata.id == id
        {
            break m;
        }
    };
    if !msg.metadata.truncation {
        return Ok(msg);
    }
    let mut tcp = TcpStream::connect(server).await?;
    let len = u16::try_from(request.len())?;
    tcp.write_all(&len.to_be_bytes()).await?;
    tcp.write_all(request).await?;
    let mut len = [0u8; 2];
    tcp.read_exact(&mut len).await?;
    let mut body = vec![0u8; usize::from(u16::from_be_bytes(len))];
    tcp.read_exact(&mut body).await?;
    Ok(Message::from_vec(&body)?)
}

/// Direct query to the configured servers (in order), like node's `Resolver`. A stub resolver
/// is not used because hickory answers localhost/loopback names itself without asking.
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
    let name = if record_type == RecordType::PTR {
        let ip: IpAddr = host
            .parse()
            .map_err(|_| anyhow::anyhow!("getHostByAddr EINVAL {host}"))?;
        Name::from(ip)
    } else {
        Name::from_utf8(host).map_err(|_| dns_error(rtype, "EBADNAME", host))?
    };
    let id: u16 = rand::random();
    let mut msg = Message::query();
    msg.metadata.id = id;
    msg.metadata.recursion_desired = true;
    msg.add_query(Query::query(name, record_type));
    let request = msg.to_vec()?;
    let mut last = dns_error(rtype, "ETIMEOUT", host);
    for ip in servers {
        let res = tokio::time::timeout(
            timeout,
            query_server(SocketAddr::new(*ip, port), &request, id),
        )
        .await;
        let res = match res {
            Ok(Ok(m)) => m,
            Ok(Err(_)) => {
                last = dns_error(rtype, "ECONNREFUSED", host);
                continue;
            }
            Err(_) => continue,
        };
        match res.metadata.response_code {
            ResponseCode::NoError => {}
            ResponseCode::NXDomain => return Err(dns_error(rtype, "ENOTFOUND", host)),
            ResponseCode::Refused => return Err(dns_error(rtype, "EREFUSED", host)),
            ResponseCode::ServFail => {
                last = dns_error(rtype, "ESERVFAIL", host);
                continue;
            }
            other => return Err(dns_error(rtype, &other.to_string().to_uppercase(), host)),
        }
        let data: Vec<RData> = res
            .answers
            .iter()
            .filter(|r| r.data.record_type() == record_type)
            .map(|r| r.data.clone())
            .collect();
        if data.is_empty() {
            return Err(dns_error(rtype, "ENODATA", host));
        }
        return Ok(data);
    }
    Err(last)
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
        let mut result = CheckResult::up(msg.clone(), Some(ping));
        // every record; the engine passes the conditions when any element matches
        result.vars.insert("record".into(), Value::Array(values));
        // upstream writes dns_last_result only when it changed
        if ctx.state.as_ref().and_then(Value::as_str) != Some(msg.as_str()) {
            result.state = Some(Value::String(msg));
        }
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
        assert_eq!(
            r.vars.get("record"),
            Some(&serde_json::json!(["1.2.3.4", "5.6.7.8"]))
        );
        assert_eq!(r.state, Some(Value::String(r.msg.clone())));
        // unchanged result: nothing to persist
        let mut c = dns_ctx(port, "A");
        c.state = Some(Value::String(r.msg.clone()));
        assert_eq!(Dns.check(&c).await.unwrap().state, None);
    }

    #[tokio::test]
    async fn loopback_ptr_asks_the_configured_resolver() {
        // nothing listens there: hickory's built-in loopback answer must not make this UP
        let sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let port = sock.local_addr().unwrap().port();
        drop(sock);
        let mut c = dns_ctx(port, "PTR");
        c.monitor.hostname = Some("127.0.0.1".into());
        c.monitor.timeout = 1.0;
        assert!(Dns.check(&c).await.is_err());
    }

    #[tokio::test]
    async fn no_records_is_enodata() {
        let port = dns_server(vec![]).await;
        let err = Dns.check(&dns_ctx(port, "MX")).await.unwrap_err();
        assert_eq!(err.to_string(), "queryMx ENODATA example.com");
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
        assert_eq!(
            values,
            vec![Value::String("a".into()), Value::String("b".into())]
        );
    }

    #[tokio::test]
    async fn resolver_list_validation() {
        let err = resolver_servers(" , ").await.unwrap_err().to_string();
        assert!(err.starts_with("No Resolver Servers specified"));
        assert_eq!(resolver_servers("1.1.1.1, ::1").await.unwrap().len(), 2);
    }
}
