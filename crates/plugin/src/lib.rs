//! Plugin contracts: monitor types and notification providers.
//! FROZEN CONTRACT: agents do not edit lib.rs; request changes from the orchestrator.
//! `notify_util.rs` is owned by the notify-a agent (shared helpers for providers).

pub mod notify_util;

use std::collections::BTreeMap;
use std::sync::Arc;

use ::async_trait::async_trait;
use chrono::{DateTime, Utc};
use ruptime_core::{
    CertInfo, ConditionVariable, DockerHost, Field, Heartbeat, JsonMap, Monitor, MonitorTypeInfo,
    ProviderInfo, Proxy, RemoteBrowser, Status,
};

pub use ::async_trait;
pub use anyhow;
pub use ruptime_core;

/// Everything a check may need. Built by the engine before each check.
#[derive(Clone)]
pub struct CheckContext {
    pub monitor: Monitor,
    /// Pre-built client honouring the monitor's proxy, `ignore_tls` and timeout.
    pub http: reqwest::Client,
    pub proxy: Option<Proxy>,
    pub docker_host: Option<DockerHost>,
    pub remote_browser: Option<RemoteBrowser>,
    /// Group monitors: current status of each active direct child.
    pub children: Vec<Status>,
    /// Names of `children`, same order.
    pub child_names: Vec<String>,
    /// Group monitors: number of paused direct children (not in `children`). A group is "empty" only
    /// when it has no children at all.
    pub children_paused: usize,
    /// `Config.data_dir`: screenshots go to `<data_dir>/screenshots/<monitor id>.png`, Docker client
    /// certificates are read from `<data_dir>/docker-tls/<hostname>/` (env DOCKER_TLS_DIR_PATH overrides).
    pub data_dir: String,
    /// All settings (upstream keys, e.g. globalpingApiToken, steamAPIKey, chromeExecutable).
    pub settings: JsonMap,
    /// Value the previous check returned in `CheckResult.state` (e.g. DNS last result), persisted by the engine.
    pub state: Option<serde_json::Value>,
    /// Previous heartbeat of this monitor (push monitors use its time).
    pub last_heartbeat: Option<Heartbeat>,
    pub now: DateTime<Utc>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct TlsInfo {
    pub valid: bool,
    pub valid_to: Option<DateTime<Utc>>,
    pub days_remaining: Option<i64>,
    pub subject: Option<String>,
    pub issuer: Option<String>,
    /// SHA-256 fingerprint of the leaf (colon-separated upper-case hex); identifies a re-issued certificate.
    pub fingerprint256: Option<String>,
    /// Whole chain as presented by the server, leaf first. Expiry notices are sent per certificate.
    pub chain: Vec<CertInfo>,
}

/// Error a check may return (inside `anyhow::Error`) when it has more than a message for a DOWN beat.
/// The engine looks for it with `err.downcast_ref::<CheckFailure>()`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckFailure {
    pub msg: String,
    /// Response body for `saveErrorResponse` (untruncated; the engine applies `responseMaxLength`).
    pub response: Option<String>,
    /// TLS info seen before the check failed, so certificate data stays current while DOWN.
    pub tls: Option<TlsInfo>,
}

impl std::fmt::Display for CheckFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.msg)
    }
}

impl std::error::Error for CheckFailure {}

/// Successful check outcome. An `Err` from `check` means DOWN with the error text as message.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CheckResult {
    /// Usually `Status::Up`; types with custom status may return others.
    pub status: Status,
    pub msg: String,
    /// Milliseconds.
    pub ping: Option<f64>,
    pub tls: Option<TlsInfo>,
    /// Values for monitor conditions (variable id -> value). An array value means "any element may match".
    pub vars: JsonMap,
    /// When `Some`, the engine persists it and passes it back as `CheckContext.state` next time.
    pub state: Option<serde_json::Value>,
    /// Response body for `saveResponse` (untruncated; the engine applies `responseMaxLength`).
    pub response: Option<String>,
}

impl CheckResult {
    pub fn up(msg: impl Into<String>, ping: Option<f64>) -> Self {
        CheckResult {
            status: Status::Up,
            msg: msg.into(),
            ping,
            ..Default::default()
        }
    }
}

#[async_trait]
pub trait MonitorType: Send + Sync {
    /// Upstream type id, e.g. "http".
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    /// Common columns/pickers used: subset of ["url", "hostname", "port", "docker_host", "remote_browser"].
    fn common(&self) -> &'static [&'static str] {
        &[]
    }
    /// Type-specific config fields (stored in `Monitor.config`).
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    fn supports_conditions(&self) -> bool {
        false
    }
    fn condition_variables(&self) -> Vec<ConditionVariable> {
        vec![]
    }
    /// Passive types (push, group, manual) are evaluated by the engine without network I/O,
    /// but still implement `check` from the context they are given.
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult>;

    fn info(&self) -> MonitorTypeInfo {
        MonitorTypeInfo {
            id: self.id().into(),
            name: self.name().into(),
            common: self.common().iter().map(|s| (*s).into()).collect(),
            fields: self.fields(),
            supports_conditions: self.supports_conditions(),
            condition_variables: self.condition_variables(),
        }
    }
}

/// Message prefixes of the engine's response-time notices (providers pick their layout by them).
pub const SLOW_RESPONSE: &str = "Slow response:";
pub const FAST_AGAIN: &str = "Response time back to normal:";

/// Input for one notification send.
#[derive(Clone, Default)]
pub struct NotifyContext {
    /// General message, e.g. "[My Site] [🔴 Down] connection refused".
    pub msg: String,
    /// Set for up/down/cert notifications, `None` for "test" sends.
    pub monitor: Option<Monitor>,
    pub heartbeat: Option<Heartbeat>,
    pub http: reqwest::Client,
    /// "Primary Base URL" setting, for links back to the dashboard.
    pub base_url: Option<String>,
    /// IANA timezone for human-readable times (server timezone setting), e.g. "Europe/Vienna".
    pub timezone: String,
    /// Start of the current/last DOWN period, for "downtime duration" texts.
    pub last_down_time: Option<DateTime<Utc>>,
    /// Extra facts for rich messages (the SMTP layout): `recent` beats `[[unix, ping, status]]`,
    /// `firstError`, `statusPages` `[{title, url}]`, and for expiry notices `kind` ("cert" /
    /// "domain"), `days`, `chain`, `domain`, `expiresOn`, `monitorId`, `monitorName`, `monitorTarget`.
    pub details: serde_json::Value,
}

#[async_trait]
pub trait Notifier: Send + Sync {
    /// Upstream provider id (the `name` field of the upstream class), e.g. "discord".
    fn id(&self) -> &'static str;
    /// Display name.
    fn name(&self) -> &'static str;
    fn fields(&self) -> Vec<Field> {
        vec![]
    }
    /// Returns a success message; `Err` text is shown to the user.
    async fn send(&self, config: &JsonMap, ctx: &NotifyContext) -> anyhow::Result<String>;

    fn info(&self) -> ProviderInfo {
        ProviderInfo {
            id: self.id().into(),
            name: self.name().into(),
            fields: self.fields(),
        }
    }
}

/// id -> implementation.
pub struct Registry<T: ?Sized> {
    map: BTreeMap<&'static str, Arc<T>>,
}

impl<T: ?Sized> Default for Registry<T> {
    fn default() -> Self {
        Registry {
            map: BTreeMap::new(),
        }
    }
}

impl<T: ?Sized> Registry<T> {
    pub fn get(&self, id: &str) -> Option<&Arc<T>> {
        self.map.get(id)
    }
    pub fn iter(&self) -> impl Iterator<Item = &Arc<T>> {
        self.map.values()
    }
    pub fn len(&self) -> usize {
        self.map.len()
    }
    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

pub type MonitorRegistry = Registry<dyn MonitorType>;
pub type NotifierRegistry = Registry<dyn Notifier>;

impl MonitorRegistry {
    pub fn from_types(items: impl IntoIterator<Item = Arc<dyn MonitorType>>) -> Self {
        let mut map = BTreeMap::new();
        for t in items {
            assert!(
                map.insert(t.id(), t.clone()).is_none(),
                "duplicate monitor type {}",
                t.id()
            );
        }
        Registry { map }
    }
}

impl NotifierRegistry {
    pub fn from_providers(items: impl IntoIterator<Item = Arc<dyn Notifier>>) -> Self {
        let mut map = BTreeMap::new();
        for t in items {
            assert!(
                map.insert(t.id(), t.clone()).is_none(),
                "duplicate provider {}",
                t.id()
            );
        }
        Registry { map }
    }
}
