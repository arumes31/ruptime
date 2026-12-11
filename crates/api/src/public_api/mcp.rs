//! MCP transport of the public API (split from public_api.rs; tools live in mcp_tools.rs).
use super::*;

// ---------- MCP (Streamable HTTP, stateless, JSON responses) ----------
// Two eras on one endpoint (spec 2026-07-28 basic/versioning, "dual-era server"): a request carrying
// `_meta` protocol version (or a modern MCP-Protocol-Version header) is served per 2026-07-28; anything
// else per the initialize-based revisions up to 2025-11-25. No session state is kept in either.

/// Initialize-based revisions, newest first; `initialize` answers with the client's version when listed.
pub(super) const LEGACY_VERSIONS: [&str; 4] =
    ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];
/// Per-request-metadata revisions.
pub(super) const MODERN_VERSIONS: [&str; 1] = ["2026-07-28"];
pub(super) const META_VERSION: &str = "io.modelcontextprotocol/protocolVersion";
/// How long clients may cache discover / tools/list results: the tool set only changes with a release.
pub(super) const TTL_MS: u64 = 3_600_000;

pub(super) fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
}

pub(super) fn rpc_result(id: Value, result: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

pub(super) fn server_info_json() -> Value {
    json!({ "name": "ruptime", "version": env!("CARGO_PKG_VERSION") })
}

pub(super) async fn mcp_h(
    State(s): State<AppState>,
    mut parts: Parts,
    body: axum::body::Bytes,
) -> Response {
    match setting_on(&s, "mcpEnabled", true).await {
        Ok(true) => {}
        Ok(false) => return fail(StatusCode::FORBIDDEN, "MCP is disabled"),
        Err(r) => return *r,
    }
    let caller = match check_api_key(&s, &mut parts, "mcp_read").await {
        Ok(k) => k,
        Err(r) => return *r,
    };
    let (method, headers) = (parts.method, parts.headers);
    // DNS rebinding guard required by the transport spec.
    let trust_proxy = ruptime_state::get_setting(&s.db, "trustProxy")
        .await
        .is_ok_and(|v| v == Some(Value::Bool(true)));
    if !origin_allowed(&headers, trust_proxy) {
        return (
            StatusCode::FORBIDDEN,
            Json(rpc_error(Value::Null, -32000, "Origin not allowed")),
        )
            .into_response();
    }
    if method != Method::POST {
        let mut res = (
            StatusCode::METHOD_NOT_ALLOWED,
            Json(rpc_error(Value::Null, -32000, "Method not allowed.")),
        )
            .into_response();
        res.headers_mut()
            .insert(header::ALLOW, HeaderValue::from_static("POST"));
        return res;
    }
    let Ok(msg) = serde_json::from_slice::<Value>(&body) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(rpc_error(Value::Null, -32700, "Parse error")),
        )
            .into_response();
    };
    match mcp_message(&s, &caller, &headers, msg).await {
        Some((status, reply)) => (status, Json(reply)).into_response(),
        None => StatusCode::ACCEPTED.into_response(),
    }
}

pub(super) fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).map(|v| v.to_str().unwrap_or_default())
}

/// `=?base64?...?=` header values (2026-07-28 Streamable HTTP "Value Encoding"); `None` if undecodable.
pub(super) fn decode_header_value(v: &str) -> Option<String> {
    use base64::Engine;
    match v
        .strip_prefix("=?base64?")
        .and_then(|r| r.strip_suffix("?="))
    {
        Some(b64) => base64::engine::general_purpose::STANDARD
            .decode(b64)
            .ok()
            .and_then(|b| String::from_utf8(b).ok()),
        None => Some(v.to_string()),
    }
}

/// UnsupportedProtocolVersionError (-32022), HTTP 400.
pub(super) fn unsupported_version(id: Value, requested: &str) -> (StatusCode, Value) {
    let supported: Vec<&str> = MODERN_VERSIONS
        .iter()
        .chain(&LEGACY_VERSIONS)
        .copied()
        .collect();
    (
        StatusCode::BAD_REQUEST,
        json!({ "jsonrpc": "2.0", "id": id, "error": {
            "code": -32022,
            "message": "Unsupported protocol version",
            "data": { "supported": supported, "requested": requested },
        } }),
    )
}

/// 2026-07-28 Server Validation: headers mirror the body, else 400 HeaderMismatch (-32020).
pub(super) fn validate_modern(
    headers: &HeaderMap,
    method: &str,
    params: &Value,
    id: &Value,
) -> Result<(), (StatusCode, Value)> {
    let mismatch = |msg: &str| (StatusCode::BAD_REQUEST, rpc_error(id.clone(), -32020, msg));
    let Some(version) = params
        .get("_meta")
        .and_then(|m| m.get(META_VERSION))
        .and_then(Value::as_str)
    else {
        return Err(mismatch(
            "Missing _meta io.modelcontextprotocol/protocolVersion",
        ));
    };
    match header_str(headers, "mcp-protocol-version") {
        None => return Err(mismatch("Missing MCP-Protocol-Version header")),
        Some(h) if h != version => {
            return Err(mismatch("MCP-Protocol-Version header does not match _meta"));
        }
        Some(_) => {}
    }
    if !MODERN_VERSIONS.contains(&version) {
        return Err(unsupported_version(id.clone(), version));
    }
    if header_str(headers, "mcp-method") != Some(method) {
        return Err(mismatch(
            "Mcp-Method header missing or does not match method",
        ));
    }
    if method == "tools/call" {
        let name = params.get("name").and_then(Value::as_str);
        let header = header_str(headers, "mcp-name").and_then(decode_header_value);
        if name.is_none() || header.as_deref() != name {
            return Err(mismatch(
                "Mcp-Name header missing or does not match params.name",
            ));
        }
    }
    Ok(())
}

/// One JSON-RPC message. `None`: a notification or response, answered with 202 and no body.
pub(super) async fn mcp_message(
    s: &AppState,
    caller: &ruptime_auth::KeyAuth,
    headers: &HeaderMap,
    msg: Value,
) -> Option<(StatusCode, Value)> {
    let invalid = || {
        Some((
            StatusCode::BAD_REQUEST,
            rpc_error(Value::Null, -32600, "Invalid Request"),
        ))
    };
    let Value::Object(msg) = msg else {
        return invalid();
    };
    if msg.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return invalid();
    }
    let Some(method) = msg.get("method").and_then(Value::as_str) else {
        // A JSON-RPC response from the client: nothing to answer.
        return if msg.contains_key("id")
            && (msg.contains_key("result") || msg.contains_key("error"))
        {
            None
        } else {
            invalid()
        };
    };
    let params = msg.get("params").cloned().unwrap_or(Value::Null);
    let header_version = header_str(headers, "mcp-protocol-version");
    let modern = params
        .get("_meta")
        .and_then(|m| m.get(META_VERSION))
        .is_some()
        || header_version.is_some_and(|v| MODERN_VERSIONS.contains(&v));
    let id_or_null = msg.get("id").cloned().unwrap_or(Value::Null);
    if modern {
        if let Err(e) = validate_modern(headers, method, &params, &id_or_null) {
            return Some(e);
        }
    } else if let Some(v) = header_version
        && !LEGACY_VERSIONS.contains(&v)
    {
        return Some(unsupported_version(id_or_null, v));
    }
    let id = msg.get("id")?.clone();
    if !(id.is_string() || id.is_i64() || id.is_u64()) {
        return invalid();
    }
    if modern {
        return Some(modern_request(s, caller, id, method, &params).await);
    }
    let reply = match method {
        "initialize" => {
            let asked = params.get("protocolVersion").and_then(Value::as_str);
            let version = asked
                .filter(|v| LEGACY_VERSIONS.contains(v))
                .unwrap_or(LEGACY_VERSIONS[0]);
            rpc_result(
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {
                        "tools": { "listChanged": false },
                        "resources": { "listChanged": false },
                        "prompts": { "listChanged": false },
                    },
                    "serverInfo": server_info_json(),
                }),
            )
        }
        "ping" => rpc_result(id, json!({})),
        "resources/list"
        | "resources/templates/list"
        | "resources/read"
        | "prompts/list"
        | "prompts/get" => match crate::mcp_tools::catalog(s, method, &params).await {
            Ok(r) => rpc_result(id, r),
            Err((code, msg)) => rpc_error(id, code, &msg),
        },
        "tools/list" => rpc_result(id, json!({ "tools": tool_list() })),
        "tools/call" => match call_tool(s, caller, &params).await {
            Ok(result) => rpc_result(id, result),
            Err(msg) => rpc_error(id, -32602, &msg),
        },
        _ => rpc_error(id, -32601, "Method not found"),
    };
    Some((StatusCode::OK, reply))
}

/// A 2026-07-28 request (headers already validated): results carry `resultType` and the server identity.
pub(super) async fn modern_request(
    s: &AppState,
    caller: &ruptime_auth::KeyAuth,
    id: Value,
    method: &str,
    params: &Value,
) -> (StatusCode, Value) {
    let mut result = match method {
        "server/discover" => json!({
            "supportedVersions": MODERN_VERSIONS,
            "capabilities": { "tools": {}, "resources": {}, "prompts": {} },
            "ttlMs": TTL_MS,
            "cacheScope": "private",
        }),
        "tools/list" => json!({ "tools": tool_list(), "ttlMs": TTL_MS, "cacheScope": "private" }),
        "tools/call" => match call_tool(s, caller, params).await {
            Ok(r) => r,
            Err(msg) => return (StatusCode::OK, rpc_error(id, -32602, &msg)),
        },
        "ping" => json!({}),
        "resources/list"
        | "resources/templates/list"
        | "resources/read"
        | "prompts/list"
        | "prompts/get" => match crate::mcp_tools::catalog(s, method, params).await {
            Ok(r) => r,
            Err((code, msg)) => return (StatusCode::OK, rpc_error(id, code, &msg)),
        },
        // The transport requires 404 for an unimplemented method (this includes `initialize`).
        _ => {
            return (
                StatusCode::NOT_FOUND,
                rpc_error(id, -32601, "Method not found"),
            );
        }
    };
    if let Value::Object(r) = &mut result {
        r.insert("resultType".into(), json!("complete"));
        r.insert(
            "_meta".into(),
            json!({ "io.modelcontextprotocol/serverInfo": server_info_json() }),
        );
    }
    (StatusCode::OK, rpc_result(id, result))
}

pub(super) fn tool_list() -> Vec<Value> {
    OPERATIONS
        .iter()
        .map(|(name, _, _, description, _)| {
            let props = if *name == "get_monitors" {
                filter_schema(false)
            } else {
                json!({})
            };
            json!({
                "name": name,
                "description": description,
                "inputSchema": { "type": "object", "properties": props },
            })
        })
        .chain(
            crate::mcp_tools::TOOLS
                .iter()
                .map(crate::mcp_tools::tool_json),
        )
        .collect()
}

/// CallToolResult with one pretty-JSON text block; `Err` (-32602) for an unknown tool.
pub(super) async fn call_tool(
    s: &AppState,
    caller: &ruptime_auth::KeyAuth,
    params: &Value,
) -> std::result::Result<Value, String> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let args = params.get("arguments").unwrap_or(&Value::Null);
    let filter: Filter = match (name, args) {
        (_, Value::Null) => Filter::default(),
        ("get_monitors", _) => serde_json::from_value(args.clone())
            .map_err(|e| format!("Invalid arguments for get_monitors: {e}"))?,
        _ => serde_json::from_value(args.clone()).unwrap_or_default(),
    };
    let outcome = match resolve(s, name, &filter).await {
        None => crate::mcp_tools::call(s, caller, name, args).await,
        found => found,
    };
    match outcome {
        None => Err(format!("Tool {name} not found")),
        Some(Ok(payload)) => Ok(json!({ "content": [{
            "type": "text",
            "text": serde_json::to_string_pretty(&payload).unwrap_or_default(),
        }] })),
        Some(Err(e)) => {
            tracing::error!(target: "mcp", "tool {name} failed: {e:#}");
            Ok(
                json!({ "content": [{ "type": "text", "text": format!("{e:#}") }], "isError": true }),
            )
        }
    }
}
