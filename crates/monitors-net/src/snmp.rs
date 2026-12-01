//! Monitor type `snmp`. Upstream: `server/monitor-types/snmp.js` (net-snmp GET of one OID, then
//! the json-query comparison). Uses the pure-Rust `async-snmp` client. SNMPv3 is noAuthNoPriv,
//! as upstream.
use std::time::{Duration, Instant};

use async_snmp::{Auth, Client, Oid, Retry, Value as SnmpValue};
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use serde_json::{Value, json};

use crate::common::{self, cfg_str};
use crate::json_query;

pub struct Snmp;

/// SNMP value as net-snmp hands it to `evaluateJsonQuery`; `None` for "no such instance".
pub fn to_json(value: &SnmpValue) -> Option<Value> {
    Some(match value {
        SnmpValue::Integer(i) => json!(i),
        SnmpValue::OctetString(b) | SnmpValue::Opaque(b) => {
            Value::String(String::from_utf8_lossy(b).into_owned())
        }
        SnmpValue::ObjectIdentifier(oid) => Value::String(oid.to_string()),
        SnmpValue::IpAddress(ip) => Value::String(std::net::Ipv4Addr::from(*ip).to_string()),
        SnmpValue::Counter32(n)
        | SnmpValue::Gauge32(n)
        | SnmpValue::UInteger32(n)
        | SnmpValue::TimeTicks(n) => json!(n),
        SnmpValue::Counter64(n) => json!(n),
        SnmpValue::NoSuchInstance => return None,
        _ => Value::Null,
    })
}

#[async_trait]
impl MonitorType for Snmp {
    fn id(&self) -> &'static str {
        "snmp"
    }
    fn name(&self) -> &'static str {
        "SNMP"
    }
    fn common(&self) -> &'static [&'static str] {
        &["hostname", "port"]
    }
    fn fields(&self) -> Vec<Field> {
        let mut f = vec![
            Field::password("radiusPassword", "Community String")
                .required()
                .placeholder("public")
                .help("This string functions as a password to authenticate and control access to SNMP-enabled devices. Match it with your SNMP device's configuration."),
            Field::text("snmpOid", "OID (Object Identifier)")
                .required()
                .placeholder("1.3.6.1.4.1.9.6.1.101")
                .help("Enter the OID for the sensor or status you want to monitor. Use network management tools like MIB browsers or SNMP software if you're unsure about the OID."),
            Field::select("snmpVersion", "SNMP Version", &[("1", "SNMPv1"), ("2c", "SNMPv2c"), ("3", "SNMPv3")])
                .default_value("2c"),
            Field::text("snmpV3Username", "SNMPv3 Username").show_when("snmpVersion", &["3"]),
        ];
        f.extend(json_query::json_query_fields());
        f
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let m = &ctx.monitor;
        let cfg = &m.config;
        let host = common::hostname(m)?;
        let port = m
            .port
            .and_then(|p| u16::try_from(p).ok())
            .filter(|p| *p != 0)
            .unwrap_or(161);
        let oid_str = cfg_str(cfg, "snmpOid").unwrap_or("");
        let oid = Oid::parse(oid_str).map_err(|e| anyhow::anyhow!("Invalid OID {oid_str}: {e}"))?;
        let community = cfg_str(cfg, "radiusPassword").unwrap_or("");
        let auth = match cfg_str(cfg, "snmpVersion").unwrap_or("2c") {
            "1" => Auth::v1(community),
            "3" => {
                let user = cfg_str(cfg, "snmpV3Username")
                    .ok_or_else(|| anyhow::anyhow!("SNMPv3 username is required"))?;
                Auth::usm(user)
            }
            _ => Auth::v2c(community),
        };
        let retries = u32::try_from(m.max_retries.max(0)).unwrap_or(0);
        let start = Instant::now();
        let client = Client::builder((host, port), auth)
            .exchange_timeout(Some(common::timeout(m)))
            .retry(if retries == 0 {
                Retry::none()
            } else {
                Retry::fixed(retries, Duration::ZERO)?
            })
            .connect()
            .await
            .map_err(|e| anyhow::anyhow!("Error creating SNMP session: {e}"))?;
        let response = client.get(&oid).await?;
        let ping = common::elapsed_ms(start);
        let varbind = response.varbinds.first().ok_or_else(|| {
            anyhow::anyhow!("No varbinds returned from SNMP session (OID: {oid_str})")
        })?;
        let value = to_json(&varbind.value).ok_or_else(|| {
            anyhow::anyhow!("The SNMP query returned that no instance exists for OID {oid_str}")
        })?;
        let msg = json_query::check_query(value, cfg).await?;
        Ok(CheckResult::up(msg, Some(ping)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_mapping() {
        assert_eq!(to_json(&SnmpValue::Integer(42)), Some(json!(42)));
        assert_eq!(
            to_json(&SnmpValue::OctetString("up".into())),
            Some(json!("up"))
        );
        assert_eq!(
            to_json(&SnmpValue::IpAddress([10, 0, 0, 1])),
            Some(json!("10.0.0.1"))
        );
        assert_eq!(to_json(&SnmpValue::TimeTicks(7)), Some(json!(7)));
        assert_eq!(to_json(&SnmpValue::NoSuchInstance), None);
        assert_eq!(to_json(&SnmpValue::NoSuchObject), Some(Value::Null));
    }

    #[tokio::test]
    async fn json_query_on_snmp_value() {
        let cfg =
            serde_json::json!({"jsonPath": "$", "jsonPathOperator": ">=", "expectedValue": "40"});
        let msg = json_query::check_query(json!(42), cfg.as_object().unwrap())
            .await
            .unwrap();
        assert_eq!(msg, "JSON query passes (comparing 42 >= 40)");
    }

    #[tokio::test]
    async fn silent_agent_times_out() {
        // a bound UDP socket that never answers
        let sock = tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut c = crate::http::tests::ctx(
            "snmp",
            "",
            json!({"snmpOid": "1.3.6.1.2.1.1.1.0", "radiusPassword": "public", "snmpVersion": "2c",
                   "jsonPath": "$", "jsonPathOperator": "==", "expectedValue": "x"}),
        );
        c.monitor.hostname = Some("127.0.0.1".into());
        c.monitor.port = Some(i32::from(sock.local_addr().unwrap().port()));
        c.monitor.timeout = 0.5;
        let start = Instant::now();
        assert!(Snmp.check(&c).await.is_err());
        assert!(start.elapsed() < Duration::from_secs(5));

        c.monitor.config.insert("snmpVersion".into(), json!("3"));
        let err = Snmp.check(&c).await.unwrap_err().to_string();
        assert_eq!(err, "SNMPv3 username is required");
    }
}
