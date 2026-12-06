//! Monitor type `websocket-upgrade`. Upstream: `server/monitor-types/websocket-upgrade.js`
//! (`ws` library): upgrade, close with 1000 and report the close code the server answers with.
//! Error texts follow the `ws` library's messages.
use std::sync::Arc;

use futures::StreamExt;
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::{Field, Monitor};
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use serde_json::Value;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::error::{ProtocolError, SubProtocolError};
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::CloseFrame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::{Error as WsError, Message};

use crate::common::{self, cfg_bool, cfg_str};

pub struct WebsocketUpgrade;

/// IANA close codes with friendly names (upstream `WS_ERR_CODE`).
fn close_code_name(code: u16) -> Option<&'static str> {
    Some(match code {
        1002 => "Protocol error",
        1003 => "Unsupported Data",
        1005 => "No Status Received",
        1006 => "Abnormal Closure",
        1007 => "Invalid frame payload data",
        1008 => "Policy Violation",
        1009 => "Message Too Big",
        1010 => "Mandatory Extension Missing",
        1011 => "Internal Error",
        1012 => "Service Restart",
        1013 => "Try Again Later",
        1014 => "Bad Gateway",
        1015 => "TLS Handshake Failed",
        3000 => "Unauthorized",
        3003 => "Forbidden",
        3008 => "Timeout",
        _ => return None,
    })
}

/// `wsSubprotocol` -> list, validated like `ws` (RFC 7230 tokens, no duplicates).
pub fn subprotocols(raw: Option<&str>) -> anyhow::Result<Vec<String>> {
    let Some(raw) = raw.filter(|r| !r.is_empty()) else {
        return Ok(vec![]);
    };
    let list: Vec<String> = raw
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect::<String>()
        .split(',')
        .map(String::from)
        .collect();
    let is_token = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "!#$%&'*+-.^_`|~".contains(c))
    };
    let unique = list.iter().enumerate().all(|(i, p)| !list[..i].contains(p));
    if !unique || !list.iter().all(|p| is_token(p)) {
        anyhow::bail!("An invalid or duplicated subprotocol was specified");
    }
    Ok(list)
}

/// Custom headers (invalid JSON is ignored) with the auth header on top, as `buildWsOptions`.
pub async fn headers(http: &reqwest::Client, m: &Monitor) -> anyhow::Result<Vec<(String, String)>> {
    let cfg = &m.config;
    let mut h: Vec<(String, String)> = cfg_str(cfg, "headers")
        .and_then(|s| serde_json::from_str::<serde_json::Map<String, Value>>(s).ok())
        .map(|map| {
            map.iter()
                .map(|(k, v)| (k.clone(), common::js_display(v)))
                .collect()
        })
        .unwrap_or_default();
    let user = cfg_str(cfg, "basic_auth_user");
    let pass = cfg_str(cfg, "basic_auth_pass");
    let auth = match cfg_str(cfg, "authMethod") {
        Some("basic") if user.is_some() || pass.is_some() => Some(common::basic_auth(user, pass)),
        Some("bearer") => cfg_str(cfg, "bearer_token").map(|t| format!("Bearer {t}")),
        Some("oauth2-cc") => common::auth_header(http, m).await?,
        _ => None,
    };
    if let Some(a) = auth {
        h.retain(|(k, _)| !k.eq_ignore_ascii_case("authorization"));
        h.push(("Authorization".into(), a));
    }
    Ok(h)
}

fn ws_error(e: WsError, ignore_accept: bool) -> Result<(String, u16), String> {
    Err(match e {
        WsError::Http(res) => format!("Unexpected server response: {}", res.status().as_u16()),
        WsError::Protocol(ProtocolError::SecWebSocketAcceptKeyMismatch) => {
            // non-compliant servers can be accepted on request
            if ignore_accept {
                return Ok(("1000 - OK".into(), 1000));
            }
            "Invalid Sec-WebSocket-Accept header".into()
        }
        WsError::Protocol(ProtocolError::SecWebSocketSubProtocolError(sp)) => match sp {
            SubProtocolError::NoSubProtocol => "Server sent no subprotocol".into(),
            SubProtocolError::InvalidSubProtocol => "Server sent an invalid subprotocol".into(),
            SubProtocolError::ServerSentSubProtocolNoneRequested => {
                "Server sent a subprotocol but none was requested".into()
            }
        },
        WsError::Io(io) => io.to_string(),
        other => other.to_string(),
    })
}

/// Upgrade, close with 1000 and wait for the server's close: (message, close code).
async fn attempt(ctx: &CheckContext) -> anyhow::Result<Result<(String, u16), String>> {
    let m = &ctx.monitor;
    let cfg = &m.config;
    let url = m
        .url
        .as_deref()
        .filter(|u| !u.is_empty())
        .ok_or_else(|| anyhow::anyhow!("URL is required"))?;
    let protocols = subprotocols(cfg_str(cfg, "wsSubprotocol"))?;
    let mut req = url.into_client_request()?;
    for (k, v) in headers(&ctx.http, m).await? {
        let name = tokio_tungstenite::tungstenite::http::HeaderName::from_bytes(k.as_bytes())?;
        req.headers_mut().insert(name, HeaderValue::from_str(&v)?);
    }
    if !protocols.is_empty() {
        req.headers_mut().insert(
            "Sec-WebSocket-Protocol",
            HeaderValue::from_str(&protocols.join(","))?,
        );
    }
    let mtls = if cfg_str(cfg, "authMethod") == Some("mtls") {
        cfg.clone()
    } else {
        Default::default()
    };
    let connector = tokio_tungstenite::Connector::Rustls(Arc::new(common::tls_config_for(
        &mtls,
        m.ignore_tls,
    )?));
    let ignore_accept = cfg_bool(cfg, "wsIgnoreSecWebsocketAcceptHeader");
    let timeout =
        std::time::Duration::from_secs_f64(if m.timeout > 0.0 { m.timeout } else { 20.0 });

    let connect =
        tokio_tungstenite::connect_async_tls_with_config(req, None, false, Some(connector));
    let mut ws = match tokio::time::timeout(timeout, connect).await {
        Err(_) => return Ok(Err("Opening handshake has timed out".into())),
        Ok(Err(e)) => return Ok(ws_error(e, ignore_accept)),
        Ok(Ok((ws, _))) => ws,
    };
    let _ = ws
        .close(Some(CloseFrame {
            code: CloseCode::Normal,
            reason: "".into(),
        }))
        .await;
    let closing = async {
        while let Some(msg) = ws.next().await {
            match msg {
                Ok(Message::Close(frame)) => {
                    return frame.map_or((String::new(), 1005), |f| {
                        (format!("{} - OK", u16::from(f.code)), u16::from(f.code))
                    });
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
        (String::new(), 1006)
    };
    Ok(Ok(tokio::time::timeout(timeout, closing)
        .await
        .unwrap_or((String::new(), 1006))))
}

#[async_trait]
impl MonitorType for WebsocketUpgrade {
    fn id(&self) -> &'static str {
        "websocket-upgrade"
    }
    fn name(&self) -> &'static str {
        "Websocket Upgrade"
    }
    fn common(&self) -> &'static [&'static str] {
        &["url"]
    }
    fn fields(&self) -> Vec<Field> {
        let mut f = vec![
            Field::text("wsSubprotocol", "Subprotocol(s)")
                .placeholder("chat, superchat")
                .help("Comma-separated list of subprotocols sent in Sec-WebSocket-Protocol."),
            common::headers_field(),
            Field::bool("wsIgnoreSecWebsocketAcceptHeader", "Ignore Sec-WebSocket-Accept header")
                .default_value(false)
                .help("Accept servers that answer the upgrade with an invalid Sec-WebSocket-Accept header."),
        ];
        f.extend(common::auth_fields(&[
            ("", "None"),
            ("basic", "HTTP Basic Auth"),
            ("bearer", "Bearer Token"),
            ("oauth2-cc", "OAuth2: Client Credentials"),
            ("mtls", "mTLS"),
        ]));
        f
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let start = std::time::Instant::now();
        let (message, code) = attempt(ctx).await?.map_err(anyhow::Error::msg)?;
        if common::check_status_code(i64::from(code), &ctx.monitor.accepted_statuscodes) {
            return Ok(CheckResult::up(message, Some(common::elapsed_ms(start))));
        }
        match close_code_name(code) {
            Some(name) => anyhow::bail!("{name}"),
            None => anyhow::bail!("Unexpected status code: {code}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::{ctx, response, serve};
    use serde_json::json;

    async fn ws_server(protocol: Option<&'static str>) -> String {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((sock, _)) = listener.accept().await {
                tokio::spawn(async move {
                    #[expect(clippy::result_large_err, reason = "signature required by tungstenite")]
                    let cb = move |_req: &tokio_tungstenite::tungstenite::handshake::server::Request,
                                   mut res: tokio_tungstenite::tungstenite::handshake::server::Response| {
                        if let Some(p) = protocol {
                            res.headers_mut().insert("Sec-WebSocket-Protocol", HeaderValue::from_static(p));
                        }
                        Ok(res)
                    };
                    if let Ok(mut ws) = tokio_tungstenite::accept_hdr_async(sock, cb).await {
                        while let Some(Ok(_)) = ws.next().await {}
                    }
                });
            }
        });
        format!("ws://{addr}")
    }

    fn ws_ctx(url: &str, accepted: &[&str], cfg: Value) -> CheckContext {
        let mut c = ctx("websocket-upgrade", url, cfg);
        c.monitor.accepted_statuscodes = accepted.iter().map(|s| s.to_string()).collect();
        c
    }

    async fn run(c: &CheckContext) -> Result<String, String> {
        WebsocketUpgrade
            .check(c)
            .await
            .map(|r| r.msg)
            .map_err(|e| e.to_string())
    }

    // Ported from upstream test/backend-test/monitors/test-websocket.js
    #[tokio::test]
    async fn upgrade_cases() {
        let url = ws_server(None).await;
        assert_eq!(
            run(&ws_ctx(&url, &["1000"], json!({}))).await,
            Ok("1000 - OK".into())
        );
        assert_eq!(
            run(&ws_ctx(&url, &["1001"], json!({}))).await,
            Err("Unexpected status code: 1000".into())
        );
        assert_eq!(
            run(&ws_ctx(&url, &[""], json!({}))).await,
            Err("Unexpected status code: 1000".into())
        );
    }

    #[tokio::test]
    async fn non_websocket_server() {
        let url = serve(|_| response("200 OK", "This is not a WebSocket server"))
            .await
            .replace("http", "ws");
        let expected = Err("Unexpected server response: 200".to_string());
        assert_eq!(run(&ws_ctx(&url, &["1000"], json!({}))).await, expected);
        let ignore = json!({"wsIgnoreSecWebsocketAcceptHeader": true});
        assert_eq!(run(&ws_ctx(&url, &["1000"], ignore)).await, expected);
    }

    #[tokio::test]
    async fn invalid_accept_header() {
        let upgrade =
            "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n";
        let url = serve(move |_| upgrade.to_string())
            .await
            .replace("http", "ws");
        assert_eq!(
            run(&ws_ctx(&url, &["1000"], json!({}))).await,
            Err("Invalid Sec-WebSocket-Accept header".into())
        );
        let ignore = json!({"wsIgnoreSecWebsocketAcceptHeader": true});
        assert_eq!(
            run(&ws_ctx(&url, &["1000"], ignore.clone())).await,
            Ok("1000 - OK".into())
        );
        // a compliant server still works with the flag set
        let good = ws_server(None).await;
        assert_eq!(
            run(&ws_ctx(&good, &["1000"], ignore)).await,
            Ok("1000 - OK".into())
        );
    }

    #[tokio::test]
    async fn subprotocol_cases() {
        let none = ws_server(None).await;
        let cfg = json!({"wsSubprotocol": "ocpp1.6"});
        assert_eq!(
            run(&ws_ctx(&none, &["1000"], cfg)).await,
            Err("Server sent no subprotocol".into())
        );
        let cfg = json!({"wsSubprotocol": "  # &  ,ocpp2.0   []  ,     ocpp1.6 ,  ,,     ;      "});
        assert_eq!(
            run(&ws_ctx(&none, &["1000"], cfg)).await,
            Err("An invalid or duplicated subprotocol was specified".into())
        );
        let test = ws_server(Some("test")).await;
        let cfg = json!({"wsSubprotocol": "invalid                        ,              test  "});
        assert_eq!(
            run(&ws_ctx(&test, &["1000"], cfg)).await,
            Ok("1000 - OK".into())
        );
        let cfg = json!({"wsSubprotocol": "invalid,test"});
        assert_eq!(
            run(&ws_ctx(&test, &["1000"], cfg)).await,
            Ok("1000 - OK".into())
        );
    }

    #[tokio::test]
    async fn header_building() {
        let m = |cfg: Value| ctx("websocket-upgrade", "ws://x", cfg).monitor;
        let http = reqwest::Client::new();
        let h = headers(&http, &m(json!({"headers": "{\"X-Test\": \"1\"}"})))
            .await
            .unwrap();
        assert_eq!(h, vec![("X-Test".to_string(), "1".to_string())]);
        assert!(
            headers(&http, &m(json!({"headers": "{ invalid-json"})))
                .await
                .unwrap()
                .is_empty()
        );
        let cfg = json!({"headers": "{\"Authorization\": \"Bearer custom-token\"}", "authMethod": "basic",
                          "basic_auth_user": "user", "basic_auth_pass": "pass"});
        let h = headers(&http, &m(cfg)).await.unwrap();
        assert_eq!(
            h,
            vec![(
                "Authorization".to_string(),
                "Basic dXNlcjpwYXNz".to_string()
            )]
        );
    }
}
