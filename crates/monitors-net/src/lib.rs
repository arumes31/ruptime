//! Monitor types. OWNER: monitors-net agent. Add a module per type; keep `all()` listing every type.
use std::sync::Arc;

use kuma_plugin::MonitorType;

pub mod http;
pub mod keyword;
pub mod json_query;
pub mod port;
pub mod ping;
pub mod dns;
pub mod websocket_upgrade;
pub mod smtp;
pub mod sip_options;
pub mod ntp;
pub mod tailscale_ping;
pub mod snmp;
pub mod globalping;
pub mod grpc_keyword;
pub mod push;
pub mod group;
pub mod manual;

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
