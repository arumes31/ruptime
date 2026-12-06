//! Monitor type `grpc-keyword`. Upstream: `server/monitor-types/grpc.js` (protobufjs + grpc-js):
//! the `.proto` text from the form is compiled at runtime (protox), the JSON body is encoded as
//! the method's input message (prost-reflect), one unary call is made (tonic) and the keyword is
//! searched in the JSON of the reply. `grpcMetadata` is not sent (upstream ignores it too).
use std::path::Path;
use std::time::Instant;

use prost::Message as _;
use prost_reflect::{DescriptorPool, DynamicMessage, MessageDescriptor, MethodDescriptor};
use ruptime_plugin::async_trait::async_trait;
use ruptime_plugin::ruptime_core::Field;
use ruptime_plugin::{CheckContext, CheckResult, MonitorType};
use tonic::codec::{Codec, DecodeBuf, Decoder, EncodeBuf, Encoder};
use tonic::transport::{ClientTlsConfig, Endpoint};
use tonic::{Code, Status};

use crate::common::{self, cfg_bool, cfg_str};

pub struct GrpcKeyword;

const PROTO_NAME: &str = "monitor.proto";

/// The form's proto source, with the well-known google types available as imports.
struct Source(String);

impl protox::file::FileResolver for Source {
    fn resolve_path(&self, path: &Path) -> Option<String> {
        (path == Path::new(PROTO_NAME)).then(|| PROTO_NAME.to_string())
    }
    fn open_file(&self, name: &str) -> Result<protox::file::File, protox::Error> {
        if name == PROTO_NAME {
            protox::file::File::from_source(name, &self.0)
        } else {
            Err(protox::Error::file_not_found(name))
        }
    }
}

pub fn compile(proto: &str) -> anyhow::Result<DescriptorPool> {
    let mut chain = protox::file::ChainFileResolver::new();
    chain.add(Source(proto.to_string()));
    chain.add(protox::file::GoogleFileResolver::new());
    let mut compiler = protox::Compiler::with_file_resolver(chain);
    compiler.include_imports(true);
    compiler
        .open_file(PROTO_NAME)
        .map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(compiler.descriptor_pool())
}

/// Service by full name (or short name), method by name or protobufjs' lowerCamelCase name.
pub fn find_method(
    pool: &DescriptorPool,
    service: &str,
    method: &str,
) -> anyhow::Result<MethodDescriptor> {
    let svc = pool
        .get_service_by_name(service)
        .or_else(|| pool.services().find(|s| s.name() == service))
        .ok_or_else(|| anyhow::anyhow!("no such service: {service}"))?;
    let lc_first = |s: &str| {
        s.chars()
            .take(1)
            .flat_map(char::to_lowercase)
            .chain(s.chars().skip(1))
            .collect::<String>()
    };
    svc.methods()
        .find(|m| m.name() == method || lc_first(m.name()) == method)
        .ok_or_else(|| anyhow::anyhow!("service[method] is not a function"))
}

/// Encodes any dynamic message, decodes into `decode`.
pub struct DynCodec(pub MessageDescriptor);

impl Codec for DynCodec {
    type Encode = DynamicMessage;
    type Decode = DynamicMessage;
    type Encoder = DynEncoder;
    type Decoder = DynDecoder;
    fn encoder(&mut self) -> DynEncoder {
        DynEncoder
    }
    fn decoder(&mut self) -> DynDecoder {
        DynDecoder(self.0.clone())
    }
}

pub struct DynEncoder;

impl Encoder for DynEncoder {
    type Item = DynamicMessage;
    type Error = Status;
    fn encode(&mut self, item: DynamicMessage, dst: &mut EncodeBuf<'_>) -> Result<(), Status> {
        item.encode(dst)
            .map_err(|e| Status::internal(e.to_string()))
    }
}

pub struct DynDecoder(MessageDescriptor);

impl Decoder for DynDecoder {
    type Item = DynamicMessage;
    type Error = Status;
    fn decode(&mut self, src: &mut DecodeBuf<'_>) -> Result<Option<DynamicMessage>, Status> {
        DynamicMessage::decode(self.0.clone(), src)
            .map(Some)
            .map_err(|e| Status::internal(e.to_string()))
    }
}

/// grpc-js style error text: "14 UNAVAILABLE: details".
fn status_text(s: &Status) -> String {
    let name = match s.code() {
        Code::Ok => "OK",
        Code::Cancelled => "CANCELLED",
        Code::Unknown => "UNKNOWN",
        Code::InvalidArgument => "INVALID_ARGUMENT",
        Code::DeadlineExceeded => "DEADLINE_EXCEEDED",
        Code::NotFound => "NOT_FOUND",
        Code::AlreadyExists => "ALREADY_EXISTS",
        Code::PermissionDenied => "PERMISSION_DENIED",
        Code::ResourceExhausted => "RESOURCE_EXHAUSTED",
        Code::FailedPrecondition => "FAILED_PRECONDITION",
        Code::Aborted => "ABORTED",
        Code::OutOfRange => "OUT_OF_RANGE",
        Code::Unimplemented => "UNIMPLEMENTED",
        Code::Internal => "INTERNAL",
        Code::Unavailable => "UNAVAILABLE",
        Code::DataLoss => "DATA_LOSS",
        Code::Unauthenticated => "UNAUTHENTICATED",
    };
    format!("{} {name}: {}", s.code() as i32, s.message())
}

/// One unary call; returns the reply as JSON text (or the code-1 "OK" text, as upstream).
async fn query(ctx: &CheckContext) -> anyhow::Result<String> {
    let cfg = &ctx.monitor.config;
    let pool = compile(cfg_str(cfg, "grpcProtobuf").unwrap_or(""))?;
    let method = find_method(
        &pool,
        cfg_str(cfg, "grpcServiceName").unwrap_or(""),
        cfg_str(cfg, "grpcMethod").unwrap_or(""),
    )?;
    let body = cfg_str(cfg, "grpcBody").unwrap_or("{}");
    let mut de = serde_json::Deserializer::from_str(body);
    let request = DynamicMessage::deserialize(method.input(), &mut de)?;

    let tls = cfg_bool(cfg, "grpcEnableTls");
    let target = cfg_str(cfg, "grpcUrl").ok_or_else(|| anyhow::anyhow!("gRPC URL is required"))?;
    let timeout = common::timeout(&ctx.monitor);
    let mut endpoint =
        Endpoint::from_shared(format!("{}://{target}", if tls { "https" } else { "http" }))?
            .timeout(timeout)
            .connect_timeout(timeout);
    if tls {
        endpoint = endpoint.tls_config(ClientTlsConfig::new().with_webpki_roots())?;
    }
    let unavailable = |e: &dyn std::fmt::Display| anyhow::anyhow!("14 UNAVAILABLE: {e}");
    let channel = endpoint.connect().await.map_err(|e| unavailable(&e))?;
    let mut grpc = tonic::client::Grpc::new(channel);
    grpc.ready().await.map_err(|e| unavailable(&e))?;
    let path = tonic::codegen::http::uri::PathAndQuery::try_from(format!(
        "/{}/{}",
        method.parent_service().full_name(),
        method.name()
    ))?;
    match grpc
        .unary(
            tonic::Request::new(request),
            path,
            DynCodec(method.output()),
        )
        .await
    {
        Ok(res) => Ok(serde_json::to_string(res.get_ref())?),
        // grpc-js code 1 (CANCELLED) is considered OK upstream
        Err(s) if s.code() == Code::Cancelled => {
            Ok(format!("1 is considered OK because {}", s.message()))
        }
        Err(s) => anyhow::bail!(status_text(&s)),
    }
}

/// Keyword verdict on the reply; `Err` text mirrors upstream verbatim (including its quotes).
pub fn evaluate(response: &str, keyword: &str, invert: bool) -> Result<String, String> {
    let found = response.contains(keyword);
    if found == invert {
        let truncated = common::truncate(response, 50, 47, "...");
        return Err(format!(
            "keyword [{keyword}] is {} in [\" + {truncated} + \"]",
            if found { "present" } else { "not" }
        ));
    }
    Ok(format!(
        "{response}, keyword [{keyword}] {} found",
        if found { "is" } else { "not" }
    ))
}

#[async_trait]
impl MonitorType for GrpcKeyword {
    fn id(&self) -> &'static str {
        "grpc-keyword"
    }
    fn name(&self) -> &'static str {
        "gRPC(s) - Keyword"
    }
    fn fields(&self) -> Vec<Field> {
        vec![
            Field::text("grpcUrl", "URL")
                .required()
                .placeholder("example.com:443"),
            Field::text("keyword", "Keyword").required(),
            Field::bool("invertKeyword", "Invert Keyword").default_value(false),
            Field::bool("grpcEnableTls", "Enable TLS").default_value(false),
            Field::text("grpcServiceName", "Proto Service Name")
                .required()
                .placeholder("Health"),
            Field::text("grpcMethod", "Proto Method")
                .required()
                .placeholder("check")
                .help("Method name is convert to camelCase format such as sayHello, check, etc."),
            Field::textarea("grpcProtobuf", "Proto Content").required(),
            Field::json("grpcBody", "Request Body").placeholder("{\n    \"key\": \"value\"\n}"),
        ]
    }
    async fn check(&self, ctx: &CheckContext) -> anyhow::Result<CheckResult> {
        let cfg = &ctx.monitor.config;
        let start = Instant::now();
        let response = query(ctx).await?;
        let ping = common::elapsed_ms(start);
        let msg = evaluate(
            &response,
            cfg_str(cfg, "keyword").unwrap_or(""),
            cfg_bool(cfg, "invertKeyword"),
        )
        .map_err(anyhow::Error::msg)?;
        Ok(CheckResult::up(msg, Some(ping)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::http::tests::ctx;
    use serde_json::json;
    use tonic::codegen::{BoxFuture, Service, http};

    const TEST_PROTO: &str = r#"
syntax = "proto3";
package test;
service TestService {
    rpc Echo (EchoRequest) returns (EchoResponse);
}
message EchoRequest { string message = 1; }
message EchoResponse { string message = 1; }
"#;

    /// test.TestService/Echo answering with a fixed message.
    #[derive(Clone)]
    struct EchoServer(MethodDescriptor, &'static str);

    impl tonic::server::NamedService for EchoServer {
        const NAME: &'static str = "test.TestService";
    }

    struct Unary(MethodDescriptor, &'static str);

    impl tonic::server::UnaryService<DynamicMessage> for Unary {
        type Response = DynamicMessage;
        type Future = BoxFuture<tonic::Response<DynamicMessage>, Status>;
        fn call(&mut self, _req: tonic::Request<DynamicMessage>) -> Self::Future {
            let mut reply = DynamicMessage::new(self.0.output());
            reply.set_field_by_name("message", prost_reflect::Value::String(self.1.into()));
            Box::pin(async move { Ok(tonic::Response::new(reply)) })
        }
    }

    impl Service<http::Request<tonic::body::Body>> for EchoServer {
        type Response = http::Response<tonic::body::Body>;
        type Error = std::convert::Infallible;
        type Future = BoxFuture<Self::Response, Self::Error>;
        fn poll_ready(
            &mut self,
            _: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Result<(), Self::Error>> {
            std::task::Poll::Ready(Ok(()))
        }
        fn call(&mut self, req: http::Request<tonic::body::Body>) -> Self::Future {
            let (method, reply) = (self.0.clone(), self.1);
            Box::pin(async move {
                let mut grpc = tonic::server::Grpc::new(DynCodec(method.input()));
                Ok(grpc.unary(Unary(method, reply), req).await)
            })
        }
    }

    async fn server(reply: &'static str) -> u16 {
        let pool = compile(TEST_PROTO).unwrap();
        let method = find_method(&pool, "test.TestService", "echo").unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let incoming = tonic::transport::server::TcpIncoming::from(listener);
        tokio::spawn(
            tonic::transport::Server::builder()
                .add_service(EchoServer(method, reply))
                .serve_with_incoming(incoming),
        );
        port
    }

    fn grpc_ctx(port: u16, keyword: &str, invert: bool) -> CheckContext {
        ctx(
            "grpc-keyword",
            "",
            json!({"grpcUrl": format!("127.0.0.1:{port}"), "grpcProtobuf": TEST_PROTO, "grpcServiceName": "test.TestService",
                   "grpcMethod": "echo", "grpcBody": "{\"message\": \"test\"}", "keyword": keyword,
                   "invertKeyword": invert, "grpcEnableTls": false}),
        )
    }

    // Ported from upstream test/backend-test/monitors/test-grpc.js
    #[tokio::test]
    async fn keyword_found_and_missing() {
        let port = server("Hello World with SUCCESS keyword").await;
        let r = GrpcKeyword
            .check(&grpc_ctx(port, "SUCCESS", false))
            .await
            .unwrap();
        assert_eq!(
            r.msg,
            r#"{"message":"Hello World with SUCCESS keyword"}, keyword [SUCCESS] is found"#
        );

        let err = GrpcKeyword
            .check(&grpc_ctx(port, "MISSING", false))
            .await
            .unwrap_err()
            .to_string();
        assert_eq!(
            err,
            r#"keyword [MISSING] is not in [" + {"message":"Hello World with SUCCESS keyword"} + "]"#
        );

        let err = GrpcKeyword
            .check(&grpc_ctx(port, "SUCCESS", true))
            .await
            .unwrap_err()
            .to_string();
        assert!(err.starts_with("keyword [SUCCESS] is present in"), "{err}");
        let r = GrpcKeyword
            .check(&grpc_ctx(port, "MISSING", true))
            .await
            .unwrap();
        assert!(r.msg.ends_with("keyword [MISSING] not found"));
    }

    #[tokio::test]
    async fn unreachable_server() {
        let err = GrpcKeyword
            .check(&grpc_ctx(1, "SUCCESS", false))
            .await
            .unwrap_err()
            .to_string();
        assert!(err.starts_with("14 UNAVAILABLE"), "{err}");
    }

    #[test]
    fn truncates_long_responses() {
        let long = format!(
            "{{\"message\":\"{} with SUCCESS keyword\"}}",
            "A".repeat(100)
        );
        let err = evaluate(&long, "MISSING", false).unwrap_err();
        assert_eq!(
            err,
            format!("keyword [MISSING] is not in [\" + {}... + \"]", &long[..47])
        );
    }
}
