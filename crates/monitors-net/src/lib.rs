//! Network monitor types (http family, port, ping, dns, websocket, smtp, sip, ntp, tailscale, snmp,
//! globalping, grpc) and the passive types (push, group, manual). OWNER: monitors-net agent.
use std::sync::Arc;

use ruptime_plugin::MonitorType;

mod common;
pub mod dns;
pub mod globalping;
pub mod group;
pub mod grpc_keyword;
pub mod http;
pub mod json_query;
mod jsonata;
pub mod keyword;
pub mod manual;
mod ntlm;
pub mod ntp;
pub mod ping;
pub mod port;
pub mod push;
pub mod sip_options;
pub mod smtp;
pub mod snmp;
pub mod tailscale_ping;
pub mod websocket_upgrade;

pub fn all() -> Vec<Arc<dyn MonitorType>> {
    vec![
        Arc::new(http::Http),
        Arc::new(keyword::Keyword),
        Arc::new(json_query::JsonQuery),
        Arc::new(port::Port),
        Arc::new(ping::Ping),
        Arc::new(dns::Dns),
        Arc::new(websocket_upgrade::WebsocketUpgrade),
        Arc::new(smtp::Smtp),
        Arc::new(sip_options::SipOptions),
        Arc::new(ntp::Ntp),
        Arc::new(tailscale_ping::TailscalePing),
        Arc::new(snmp::Snmp),
        Arc::new(globalping::Globalping),
        Arc::new(grpc_keyword::GrpcKeyword),
        Arc::new(push::Push),
        Arc::new(group::Group),
        Arc::new(manual::Manual),
    ]
}
