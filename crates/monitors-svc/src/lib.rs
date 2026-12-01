//! Monitor types. OWNER: monitors-svc agent. Add a module per type; keep `all()` listing every type.
use std::sync::Arc;

use kuma_plugin::MonitorType;

pub mod postgres;
pub mod mysql;
pub mod sqlserver;
pub mod mongodb;
pub mod redis;
pub mod mqtt;
pub mod rabbitmq;
pub mod kafka_producer;
pub mod sftp;
pub mod docker;
pub mod pm2;
pub mod system_service;
pub mod steam;
pub mod gamedig;
pub mod real_browser;
pub mod oracledb;
pub mod radius;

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
