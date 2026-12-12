//! Local mock HTTP server and fixtures for provider tests (no external network).
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use ruptime_plugin::NotifyContext;
use ruptime_plugin::ruptime_core::{Heartbeat, JsonMap, Monitor, Status};
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct Captured {
    pub method: String,
    /// Path and query, e.g. "/message?token=x".
    pub uri: String,
    pub headers: HeaderMap,
    pub body: Vec<u8>,
}

impl Captured {
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    pub fn header(&self, k: &str) -> String {
        self.headers
            .get(k)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string()
    }
    /// Parsed `application/x-www-form-urlencoded` body or query string.
    pub fn form(&self) -> Vec<(String, String)> {
        url::form_urlencoded::parse(&self.body)
            .into_owned()
            .collect()
    }
    pub fn query(&self) -> Vec<(String, String)> {
        let q = self.uri.split_once('?').map(|(_, q)| q).unwrap_or("");
        url::form_urlencoded::parse(q.as_bytes())
            .into_owned()
            .collect()
    }
    pub fn path(&self) -> &str {
        self.uri.split('?').next().unwrap_or("")
    }
}

type Shared = Arc<(u16, String, Mutex<Vec<Captured>>)>;

pub struct Mock {
    /// "http://127.0.0.1:<port>"
    pub url: String,
    state: Shared,
}

impl Mock {
    pub fn requests(&self) -> Vec<Captured> {
        self.state.2.lock().map(|v| v.clone()).unwrap_or_default()
    }
    /// The single captured request (panics in tests otherwise).
    pub fn one(&self) -> Captured {
        let r = self.requests();
        assert_eq!(r.len(), 1, "expected exactly one request, got {r:?}");
        r[0].clone()
    }
}

async fn handler(
    State(s): State<Shared>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, String) {
    let uri = uri
        .path_and_query()
        .map(|p| p.to_string())
        .unwrap_or_default();
    if let Ok(mut v) = s.2.lock() {
        v.push(Captured {
            method: method.to_string(),
            uri,
            headers,
            body: body.to_vec(),
        });
    }
    (
        StatusCode::from_u16(s.0).unwrap_or(StatusCode::OK),
        s.1.clone(),
    )
}

/// Start a server answering every request with `status` and `body`.
pub async fn mock(status: u16, body: &str) -> Mock {
    let state: Shared = Arc::new((status, body.to_string(), Mutex::new(vec![])));
    let app = axum::Router::new()
        .fallback(handler)
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind");
    let addr = listener.local_addr().expect("addr");
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    Mock {
        url: format!("http://{addr}"),
        state,
    }
}

pub fn cfg(v: Value) -> JsonMap {
    match v {
        Value::Object(m) => m,
        _ => JsonMap::new(),
    }
}

pub fn monitor() -> Monitor {
    Monitor {
        id: 1,
        name: "My Site".into(),
        url: Some("https://example.com".into()),
        ..Default::default()
    }
}

fn ctx(msg: &str, status: Option<Status>) -> NotifyContext {
    NotifyContext {
        msg: msg.into(),
        monitor: status.map(|_| monitor()),
        heartbeat: status.map(|status| Heartbeat {
            monitor_id: 1,
            status,
            msg: "beat msg".into(),
            time: chrono::DateTime::from_timestamp(1_700_000_000, 0).unwrap_or_default(),
            ping: Some(42.0),
            important: true,
            ..Default::default()
        }),
        http: reqwest::Client::new(),
        base_url: None,
        timezone: "UTC".into(),
        last_down_time: None,
        details: Default::default(),
    }
}

pub fn test_ctx() -> NotifyContext {
    ctx("Test message", None)
}
pub fn down_ctx() -> NotifyContext {
    ctx("[My Site] [🔴 Down] beat msg", Some(Status::Down))
}
pub fn up_ctx() -> NotifyContext {
    ctx("[My Site] [✅ Up] beat msg", Some(Status::Up))
}
