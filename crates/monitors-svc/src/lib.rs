//! Monitor types. OWNER: monitors-svc agent. Add a module per type; keep `all()` listing every type.
use std::sync::Arc;

use ruptime_plugin::MonitorType;

mod util;

pub mod docker;
pub mod gamedig;
pub mod kafka_producer;
pub mod mongodb;
pub mod mqtt;
pub mod mysql;
pub mod oracledb;
pub mod pm2;
pub mod postgres;
pub mod rabbitmq;
pub mod radius;
pub mod real_browser;
pub mod redis;
pub mod sftp;
pub mod sqlserver;
pub mod steam;
pub mod system_service;

pub fn all() -> Vec<Arc<dyn MonitorType>> {
    vec![
        Arc::new(postgres::Postgres),
        Arc::new(mysql::Mysql),
        Arc::new(sqlserver::Sqlserver),
        Arc::new(mongodb::Mongodb),
        Arc::new(redis::Redis),
        Arc::new(mqtt::Mqtt),
        Arc::new(rabbitmq::Rabbitmq),
        Arc::new(kafka_producer::KafkaProducer),
        Arc::new(sftp::Sftp),
        Arc::new(docker::Docker),
        Arc::new(pm2::Pm2),
        Arc::new(system_service::SystemService),
        Arc::new(steam::Steam),
        Arc::new(gamedig::Gamedig),
        Arc::new(real_browser::RealBrowser),
        Arc::new(oracledb::Oracledb),
        Arc::new(radius::Radius),
    ]
}
