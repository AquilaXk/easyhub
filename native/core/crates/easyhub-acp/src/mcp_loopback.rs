//! Reusable loopback HTTP+Bearer JSON-RPC MCP transport server, shared by session tool servers
//! and daemon inbound orchestration MCP servers.
//!
//! Enforces loopback-only binding (`127.0.0.1:0`), mandatory `Authorization: Bearer <token>`,
//! `Origin` header rejection (browser CSRF/DNS-rebinding defense), bounded request body size,
//! bounded batch size, and clean RFC 9112 §9.6 request-body draining before refusing.

use std::convert::Infallible;
use std::sync::Arc;

use async_trait::async_trait;
use bytes::Bytes;
use easyhub_rt::TaskClass;
use http_body_util::BodyExt;
use http_body_util::Full;
use hyper::Method;
use hyper::Request;
use hyper::Response;
use hyper::StatusCode;
use hyper::body::Incoming as Body;
use hyper::header;
use hyper::service::service_fn;
use hyper_util::rt::TokioIo;
use serde_json::Value;
use serde_json::json;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

/// Canonical MCP endpoint path served by loopback HTTP MCP servers and [`crate::mcp_bridge`].
pub const MCP_PATH: &str = "/mcp";
/// Supported MCP protocol revisions, newest first.
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];

// WHY: bounds a single inbound HTTP MCP request body so untrusted clients cannot exhaust daemon memory.
pub const MAX_MCP_BODY_BYTES: usize = 256 * 1024;
// WHY: bounds JSON-RPC batch fan-out per HTTP request to prevent unbounded task spawning.
pub const MAX_MCP_BATCH_LEN: usize = 16;
// WHY: fail-closed upper bound on presented bearer tokens before auth lookup or constant-time compare.
pub const MAX_BEARER_TOKEN_BYTES: usize = 256;

/// Negotiates the MCP protocol version: echoes a supported requested revision or falls back to the newest.
pub fn negotiate_protocol_version(requested: Option<&str>) -> &'static str {
    let asked = requested.unwrap_or_default();
    SUPPORTED_PROTOCOL_VERSIONS.iter().copied().find(|v| *v == asked).unwrap_or(SUPPORTED_PROTOCOL_VERSIONS[0])
}

/// Fail-closed authentication refusal returned by [`LoopbackMcpHandler::authenticate`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthReject {
    Unauthorized,
    Forbidden,
}

impl AuthReject {
    fn status_code(self) -> StatusCode {
        match self {
            Self::Unauthorized => StatusCode::UNAUTHORIZED,
            Self::Forbidden => StatusCode::FORBIDDEN,
        }
    }
}

/// Handler plugged into [`LoopbackMcpServer`] for bearer authentication and JSON-RPC message dispatch.
#[async_trait]
pub trait LoopbackMcpHandler: Send + Sync + 'static {
    type AuthContext: Send + Sync + 'static;

    /// Authenticates `bearer_token` (already length-bounded and stripped of `Bearer `).
    /// Returning `Err(reject)` fails closed with `401 Unauthorized` or `403 Forbidden`.
    async fn authenticate(&self, bearer_token: &str) -> Result<Self::AuthContext, AuthReject>;

    /// Dispatches one parsed JSON-RPC message under `auth`. Returns `None` for notifications/responses.
    async fn handle_message(&self, auth: &Self::AuthContext, message: &Value) -> Option<Value>;
}

/// Running loopback HTTP+Bearer MCP server. Dropping it cancels the listener and active connections.
pub struct LoopbackMcpServer {
    port: u16,
    stop: CancellationToken,
}

impl Drop for LoopbackMcpServer {
    fn drop(&mut self) {
        self.stop.cancel();
    }
}

type Reply = Response<Full<Bytes>>;

fn plain(status: StatusCode) -> Reply {
    let mut response = Response::new(Full::new(Bytes::new()));
    *response.status_mut() = status;
    response
}

fn plain_close(status: StatusCode) -> Reply {
    let mut response = plain(status);
    response.headers_mut().insert(header::CONNECTION, header::HeaderValue::from_static("close"));
    response
}

fn answered(message: Value) -> Reply {
    let mut response = Response::new(Full::new(Bytes::from(message.to_string())));
    response.headers_mut().insert(header::CONTENT_TYPE, header::HeaderValue::from_static("application/json"));
    response
}

/// Reads and discards up to [`MAX_MCP_BODY_BYTES`] of a refused request body before replying (RFC 9112 §9.6).
async fn refused(mut body: Body, status: StatusCode) -> Reply {
    let mut drained = 0usize;
    while drained < MAX_MCP_BODY_BYTES {
        match body.frame().await {
            Some(Ok(frame)) => {
                if let Some(data) = frame.data_ref() {
                    drained = drained.saturating_add(data.len());
                }
            }
            _ => break,
        }
    }
    plain(status)
}

async fn read_bounded_body(mut body: Body, max_bytes: usize) -> Result<Vec<u8>, StatusCode> {
    let mut out = Vec::new();
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| StatusCode::BAD_REQUEST)?;
        if let Some(chunk) = frame.data_ref() {
            if out.len().saturating_add(chunk.len()) > max_bytes {
                return Err(StatusCode::PAYLOAD_TOO_LARGE);
            }
            out.extend_from_slice(chunk);
        }
    }
    Ok(out)
}

impl LoopbackMcpServer {
    /// Binds `127.0.0.1:0` and serves `/mcp` until stopped or dropped.
    pub async fn start<H: LoopbackMcpHandler>(handler: Arc<H>) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let stop = CancellationToken::new();
        let stopped = stop.clone();
        drop(easyhub_rt::spawn("mcp.loopback", TaskClass::Work, async move {
            loop {
                let stream = tokio::select! {
                    () = stopped.cancelled() => return,
                    accepted = listener.accept() => match accepted {
                        Ok((stream, _)) => stream,
                        Err(_) => continue,
                    },
                };
                let (handler, stopped) = (handler.clone(), stopped.clone());
                drop(easyhub_rt::spawn("mcp.loopback.conn", TaskClass::Work, async move {
                    let service = service_fn(move |request| {
                        let handler = handler.clone();
                        async move { Ok::<_, Infallible>(handle_http_request(&handler, request).await) }
                    });
                    let connection = hyper::server::conn::http1::Builder::new().serve_connection(TokioIo::new(stream), service);
                    tokio::select! {
                        () = stopped.cancelled() => {}
                        _ = connection => {}
                    }
                }));
            }
        }));
        Ok(Self { port, stop })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}{MCP_PATH}", self.port)
    }

    pub fn stop(&self) {
        self.stop.cancel();
    }
}

async fn handle_http_request<H: LoopbackMcpHandler>(handler: &Arc<H>, request: Request<Body>) -> Reply {
    if request.headers().contains_key(header::ORIGIN) {
        return refused(request.into_body(), StatusCode::UNAUTHORIZED).await;
    }
    let mut auth_headers = request.headers().get_all(header::AUTHORIZATION).iter();
    let bearer = match (auth_headers.next(), auth_headers.next()) {
        (Some(value), None) => {
            value.to_str().ok().and_then(|v| v.strip_prefix("Bearer ")).filter(|token| !token.is_empty() && token.len() <= MAX_BEARER_TOKEN_BYTES)
        }
        _ => None,
    };
    let Some(token) = bearer else {
        return refused(request.into_body(), StatusCode::UNAUTHORIZED).await;
    };
    let auth = match handler.authenticate(token).await {
        Ok(auth) => Arc::new(auth),
        Err(reject) => return refused(request.into_body(), reject.status_code()).await,
    };
    if request.uri().path() != MCP_PATH {
        return refused(request.into_body(), StatusCode::NOT_FOUND).await;
    }
    if request.method() != Method::POST {
        return refused(request.into_body(), StatusCode::METHOD_NOT_ALLOWED).await;
    }
    let body = match read_bounded_body(request.into_body(), MAX_MCP_BODY_BYTES).await {
        Ok(bytes) => bytes,
        Err(status) => return plain_close(status),
    };
    let Ok(message) = serde_json::from_slice::<Value>(&body) else {
        return answered(json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": { "code": -32700, "message": "the body is not valid JSON" }
        }));
    };
    match message {
        Value::Array(batch) => {
            if batch.is_empty() || batch.len() > MAX_MCP_BATCH_LEN {
                return answered(json!({
                    "jsonrpc": "2.0",
                    "id": null,
                    "error": {
                        "code": -32600,
                        "message": format!("batch size must be between 1 and {MAX_MCP_BATCH_LEN}")
                    }
                }));
            }
            let mut tasks = tokio::task::JoinSet::new();
            for (index, item) in batch.into_iter().enumerate() {
                let handler = handler.clone();
                let auth = auth.clone();
                tasks.spawn(async move { (index, handler.handle_message(&auth, &item).await) });
            }
            let mut ordered: Vec<(usize, Value)> = Vec::new();
            while let Some(joined) = tasks.join_next().await {
                if let Ok((index, Some(answer))) = joined {
                    ordered.push((index, answer));
                }
            }
            ordered.sort_by_key(|(index, _)| *index);
            let answers: Vec<Value> = ordered.into_iter().map(|(_, answer)| answer).collect();
            if answers.is_empty() { plain(StatusCode::ACCEPTED) } else { answered(Value::Array(answers)) }
        }
        single => match handler.handle_message(&auth, &single).await {
            Some(answer) => answered(answer),
            None => plain(StatusCode::ACCEPTED),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    struct EchoHandler {
        expected: String,
    }

    #[async_trait]
    impl LoopbackMcpHandler for EchoHandler {
        type AuthContext = String;

        async fn authenticate(&self, bearer_token: &str) -> Result<Self::AuthContext, AuthReject> {
            if bearer_token == self.expected { Ok("ok".to_owned()) } else { Err(AuthReject::Unauthorized) }
        }

        async fn handle_message(&self, _auth: &Self::AuthContext, message: &Value) -> Option<Value> {
            let id = message.get("id").filter(|id| !id.is_null())?.clone();
            Some(json!({ "jsonrpc": "2.0", "id": id, "result": { "ok": true } }))
        }
    }

    async fn raw_http(port: u16, request: &str) -> (u16, String) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf).into_owned();
        let split = text.find("\r\n\r\n").unwrap();
        let status: u16 = text[..split].split(' ').nth(1).unwrap().parse().unwrap();
        (status, text[split + 4..].to_owned())
    }

    #[tokio::test]
    async fn enforces_bearer_origin_body_cap_and_batch_cap_fail_closed() {
        let _ = easyhub_rt::testing::tokens();
        let server = LoopbackMcpServer::start(Arc::new(EchoHandler { expected: "secret-tok".to_owned() })).await.unwrap();
        let port = server.port();

        // Missing or wrong bearer -> 401.
        let (status, _) = raw_http(port, "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}").await;
        assert_eq!(status, 401);

        // Origin header -> 401 even with valid bearer (browser CSRF defense).
        let (status, _) = raw_http(
            port,
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret-tok\r\nOrigin: https://evil.example\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
        )
        .await;
        assert_eq!(status, 401);

        // Oversized body (> MAX_MCP_BODY_BYTES) -> 413.
        let huge = "a".repeat(MAX_MCP_BODY_BYTES + 64);
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret-tok\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{huge}",
            huge.len()
        );
        let (status, _) = raw_http(port, &req).await;
        assert_eq!(status, 413);

        // Oversized batch (> MAX_MCP_BATCH_LEN) -> JSON-RPC -32600 error.
        let batch: Vec<Value> = (0..=MAX_MCP_BATCH_LEN).map(|i| json!({ "jsonrpc": "2.0", "id": i, "method": "ping" })).collect();
        let body = Value::Array(batch).to_string();
        let req = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret-tok\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        let (status, resp) = raw_http(port, &req).await;
        assert_eq!(status, 200);
        let parsed: Value = serde_json::from_str(&resp).unwrap();
        assert_eq!(parsed["error"]["code"], -32600);

        // Duplicate Authorization headers -> 401 fail-closed.
        let (status, _) = raw_http(
            port,
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret-tok\r\nAuthorization: Bearer other\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}",
        )
        .await;
        assert_eq!(status, 401);

        // Wrong path -> 404, non-POST -> 405.
        let (status, _) =
            raw_http(port, "POST /other HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret-tok\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}")
                .await;
        assert_eq!(status, 404);
        let (status, _) = raw_http(port, "GET /mcp HTTP/1.1\r\nHost: 127.0.0.1\r\nAuthorization: Bearer secret-tok\r\nConnection: close\r\n\r\n").await;
        assert_eq!(status, 405);

        // Valid request via mcp_bridge::post succeeds.
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
        std::thread::spawn(move || {
            let res = crate::mcp_bridge::post(port, "secret-tok", r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#);
            let _ = reply_tx.send(res);
        });
        let reply = reply_rx.await.unwrap().unwrap().unwrap();
        let parsed: Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(parsed["result"]["ok"], true);
    }
}
