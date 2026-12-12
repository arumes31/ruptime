//! Test helpers: a local mock HTTP server that records requests, and notify contexts.
use std::sync::{Arc, Mutex};

use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use chrono::TimeZone;
use ruptime_plugin::NotifyContext;
use ruptime_plugin::ruptime_core::{Heartbeat, JsonMap, Monitor, Status};
use serde_json::Value;

#[derive(Debug, Clone)]
pub struct Req {
    pub method: Method,
    /// Path plus query, e.g. `/send?x=1`.
    pub uri: String,
    pub headers: HeaderMap,
    pub body: Bytes,
}

impl Req {
    pub fn path(&self) -> &str {
        self.uri.split('?').next().unwrap_or_default()
    }
    pub fn header(&self, name: &str) -> String {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default()
            .to_string()
    }
    pub fn json(&self) -> Value {
        serde_json::from_slice(&self.body).unwrap_or(Value::Null)
    }
    pub fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
    /// Form-urlencoded body (or query string) as key/value pairs.
    pub fn form(&self) -> Vec<(String, String)> {
        url::form_urlencoded::parse(&self.body)
            .into_owned()
            .collect()
    }
    pub fn query(&self) -> Vec<(String, String)> {
        let q = self.uri.split_once('?').map(|(_, q)| q).unwrap_or_default();
        url::form_urlencoded::parse(q.as_bytes())
            .into_owned()
            .collect()
    }
}

pub struct Mock {
    /// `http://127.0.0.1:<port>`
    pub url: String,
    reqs: Arc<Mutex<Vec<Req>>>,
}

impl Mock {
    pub fn reqs(&self) -> Vec<Req> {
        self.reqs.lock().map(|r| r.clone()).unwrap_or_default()
    }
    /// The only request received; panics (test failure) otherwise.
    pub fn one(&self) -> Req {
        let r = self.reqs();
        assert_eq!(r.len(), 1, "expected exactly one request, got {r:?}");
        r[0].clone()
    }
}

/// Start a mock server answering every request with `status` and `body` (JSON content type when it parses).
/// Also points `util::api()` endpoints of this thread at it.
pub async fn mock(status: u16, body: &str) -> Mock {
    let reqs: Arc<Mutex<Vec<Req>>> = Arc::default();
    let rec = reqs.clone();
    let body = body.to_string();
    let app = axum::Router::new().fallback(
        move |method: Method, uri: Uri, headers: HeaderMap, b: Bytes| {
            let rec = rec.clone();
            let body = body.clone();
            async move {
                let uri = uri
                    .path_and_query()
                    .map(|p| p.to_string())
                    .unwrap_or_default();
                if let Ok(mut r) = rec.lock() {
                    r.push(Req {
                        method,
                        uri,
                        headers,
                        body: b,
                    });
                }
                let ct = if serde_json::from_str::<Value>(&body).is_ok() {
                    "application/json"
                } else {
                    "text/plain"
                };
                (
                    StatusCode::from_u16(status).unwrap_or(StatusCode::OK),
                    [("content-type", ct)],
                    body,
                )
            }
        },
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind mock");
    let url = format!("http://{}", listener.local_addr().expect("addr"));
    tokio::spawn(async move { axum::serve(listener, app).await });
    crate::util::API_BASE.with(|b| *b.borrow_mut() = Some(url.clone()));
    Mock { url, reqs }
}

pub fn cfg(v: Value) -> JsonMap {
    match v {
        Value::Object(m) => m,
        _ => JsonMap::new(),
    }
}

pub fn monitor() -> Monitor {
    Monitor {
        id: 7,
        name: "My Site".into(),
        kind: "http".into(),
        url: Some("https://example.com".into()),
        ..Default::default()
    }
}

pub fn heartbeat(status: Status) -> Heartbeat {
    Heartbeat {
        monitor_id: 7,
        status,
        msg: if status == Status::Down {
            "connection refused".into()
        } else {
            "200 - OK".into()
        },
        time: chrono::Utc
            .with_ymd_and_hms(2026, 1, 2, 3, 4, 5)
            .single()
            .unwrap_or_default(),
        important: true,
        ..Default::default()
    }
}

/// "test" send: no monitor, no heartbeat.
pub fn ctx_test() -> NotifyContext {
    NotifyContext {
        msg: "ruptime Testing".into(),
        monitor: None,
        heartbeat: None,
        http: reqwest::Client::new(),
        base_url: None,
        timezone: "UTC".into(),
        last_down_time: None,
        details: Default::default(),
    }
}

pub fn ctx_status(status: Status) -> NotifyContext {
    let msg = if status == Status::Down {
        "[My Site] [🔴 Down] connection refused"
    } else {
        "[My Site] [✅ Up] 200 - OK"
    };
    NotifyContext {
        msg: msg.into(),
        monitor: Some(monitor()),
        heartbeat: Some(heartbeat(status)),
        http: reqwest::Client::new(),
        base_url: Some("https://ruptime.example".into()),
        timezone: "UTC".into(),
        last_down_time: None,
        details: Default::default(),
    }
}

pub fn ctx_down() -> NotifyContext {
    ctx_status(Status::Down)
}

pub fn ctx_up() -> NotifyContext {
    ctx_status(Status::Up)
}
