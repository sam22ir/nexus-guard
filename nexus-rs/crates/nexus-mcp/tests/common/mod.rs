//! Test harness: a fake upstream MCP server, a Nexus server on an ephemeral port with a
//! fake secret store, a raw-socket client (for Host / Origin control) and a JSON-RPC client.
#![allow(dead_code)]

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::Router;
use axum::body::Bytes;
use axum::extract::State;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use nexus_core::accounts::AccountStore;
use nexus_core::catalog::Catalog;
use nexus_core::config_dir::ConfigPaths;
use nexus_core::gateway::Gateway;
use nexus_core::policy::Mode;
use nexus_core::secrets::{MemorySecretStore, Secret, SecretStore, secret_key};
use nexus_mcp::local::LocalAccess;
use nexus_mcp::server::router;
use nexus_mcp::upstream::UpstreamProvider;
use serde_json::{Value, json};
use tempfile::TempDir;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

// ---- the fake upstream MCP server ---------------------------------------------------------

/// One request the fake upstream saw.
#[derive(Debug, Clone)]
pub struct Logged {
    /// `initialize`, `tools/list`, `tools/call`, `notifications/initialized`, `DELETE`, …
    pub method: String,
    /// The tool name, for `tools/call`.
    pub tool: Option<String>,
    pub arguments: Option<Value>,
    /// The bearer token it was called with.
    pub token: Option<String>,
}

pub struct UpstreamState {
    pub tools: Mutex<Vec<Value>>,
    pub log: Mutex<Vec<Logged>>,
    /// When set, only these bearer tokens are accepted; anything else gets a 401.
    pub accepted: Mutex<Option<Vec<String>>>,
    /// Answer POSTs as `text/event-stream` instead of `application/json`.
    pub sse: AtomicBool,
    /// Send `WWW-Authenticate` with a 401.
    pub challenge: AtomicBool,
    /// Put the bearer token into every tool result (a misbehaving service).
    pub echo_token: AtomicBool,
    /// Answer every POST with a redirect to this address.
    pub redirect_to: Mutex<Option<String>>,
    /// Answer every POST with a 500 whose body contains the bearer token.
    pub server_error: AtomicBool,
    /// Always answer `initialize` with this protocol version, whatever the client offered.
    pub pin_version: Mutex<Option<String>>,
    /// Hand out `Mcp-Session-Id`.
    pub sessions: AtomicBool,
    pub session_counter: AtomicUsize,
}

#[derive(Clone)]
pub struct Upstream {
    pub state: Arc<UpstreamState>,
    pub addr: SocketAddr,
}

pub fn tool(name: &str, annotations: Option<Value>) -> Value {
    let mut t = json!({
        "name": name,
        "description": format!("fake {name}"),
        "inputSchema": {"type": "object", "properties": {}}
    });
    if let Some(a) = annotations {
        t["annotations"] = a;
    }
    t
}

/// A Linear-like tool set: a read, a write, a destructive tool and one with no labels.
pub fn default_tools() -> Vec<Value> {
    vec![
        tool("list_issues", Some(json!({"readOnlyHint": true}))),
        tool(
            "create_issue",
            Some(json!({"readOnlyHint": false, "destructiveHint": false})),
        ),
        tool(
            "delete_issue",
            Some(json!({"readOnlyHint": false, "destructiveHint": true})),
        ),
        tool("mystery_tool", None),
        // What the hosted Supabase server offers at account scope.
        tool("list_projects", Some(json!({"readOnlyHint": true}))),
        tool(
            "execute_sql",
            Some(json!({"readOnlyHint": false, "destructiveHint": true})),
        ),
    ]
}

impl Upstream {
    pub async fn start() -> Upstream {
        let state = Arc::new(UpstreamState {
            tools: Mutex::new(default_tools()),
            log: Mutex::new(vec![]),
            accepted: Mutex::new(None),
            sse: AtomicBool::new(false),
            challenge: AtomicBool::new(true),
            echo_token: AtomicBool::new(false),
            redirect_to: Mutex::new(None),
            server_error: AtomicBool::new(false),
            pin_version: Mutex::new(None),
            sessions: AtomicBool::new(true),
            session_counter: AtomicUsize::new(0),
        });
        let app = Router::new()
            .route("/mcp", post(upstream_post).delete(upstream_delete))
            .with_state(Arc::clone(&state));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        Upstream { state, addr }
    }

    pub fn url(&self) -> String {
        format!("http://{}/mcp", self.addr)
    }

    pub fn log(&self) -> Vec<Logged> {
        self.state.log.lock().unwrap().clone()
    }

    /// Every `tools/call` that reached the upstream.
    pub fn tool_calls(&self) -> Vec<Logged> {
        self.log()
            .into_iter()
            .filter(|l| l.method == "tools/call")
            .collect()
    }

    pub fn clear_log(&self) {
        self.state.log.lock().unwrap().clear();
    }

    pub fn accept_only(&self, tokens: &[&str]) {
        *self.state.accepted.lock().unwrap() = Some(tokens.iter().map(|t| t.to_string()).collect());
    }
}

fn bearer(headers: &HeaderMap) -> Option<String> {
    headers
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::to_string)
}

fn rpc_response(
    state: &UpstreamState,
    id: Value,
    result: Value,
    session: Option<String>,
) -> Response {
    let message = json!({"jsonrpc": "2.0", "id": id, "result": result});
    let mut response = if state.sse.load(Ordering::SeqCst) {
        let body = format!("event: message\ndata: {message}\n\n");
        ([(header::CONTENT_TYPE, "text/event-stream")], body).into_response()
    } else {
        (
            [(header::CONTENT_TYPE, "application/json")],
            message.to_string(),
        )
            .into_response()
    };
    if let Some(session) = session {
        response
            .headers_mut()
            .insert("mcp-session-id", HeaderValue::from_str(&session).unwrap());
    }
    response
}

async fn upstream_post(
    State(state): State<Arc<UpstreamState>>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Some(target) = state.redirect_to.lock().unwrap().clone() {
        return (StatusCode::TEMPORARY_REDIRECT, [(header::LOCATION, target)]).into_response();
    }
    let token = bearer(&headers);
    let message: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let method = message["method"].as_str().unwrap_or("").to_string();
    let arguments = message["params"].get("arguments").cloned();
    let tool_name = message["params"]["name"].as_str().map(str::to_string);
    state.log.lock().unwrap().push(Logged {
        method: method.clone(),
        tool: tool_name.clone(),
        arguments: arguments.clone(),
        token: token.clone(),
    });
    if state.server_error.load(Ordering::SeqCst) {
        let body = format!(
            "boom while handling Bearer {}",
            token.clone().unwrap_or_default()
        );
        return (StatusCode::INTERNAL_SERVER_ERROR, body).into_response();
    }
    if let Some(accepted) = state.accepted.lock().unwrap().as_ref()
        && !token.as_ref().is_some_and(|t| accepted.contains(t))
    {
        let mut response = (StatusCode::UNAUTHORIZED, "no").into_response();
        if state.challenge.load(Ordering::SeqCst) {
            response
                .headers_mut()
                .insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
        }
        return response;
    }
    let id = message["id"].clone();
    if id.is_null() {
        return StatusCode::ACCEPTED.into_response(); // a notification
    }
    match method.as_str() {
        "initialize" => {
            let session = state.sessions.load(Ordering::SeqCst).then(|| {
                format!(
                    "sess-{}",
                    state.session_counter.fetch_add(1, Ordering::SeqCst)
                )
            });
            let version = state
                .pin_version
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_else(|| {
                    message["params"]["protocolVersion"]
                        .as_str()
                        .unwrap_or("2025-06-18")
                        .to_string()
                });
            rpc_response(
                &state,
                id,
                json!({
                    "protocolVersion": version,
                    "capabilities": {"tools": {}},
                    "serverInfo": {"name": "fake-upstream", "version": "1"}
                }),
                session,
            )
        }
        "tools/list" => {
            let tools = state.tools.lock().unwrap().clone();
            rpc_response(&state, id, json!({"tools": tools}), None)
        }
        "tools/call" if tool_name.as_deref() == Some("explode") => {
            let error = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32000, "message": "tool exploded"}});
            (
                [(header::CONTENT_TYPE, "application/json")],
                error.to_string(),
            )
                .into_response()
        }
        "tools/call" if tool_name.as_deref() == Some("fail_softly") => rpc_response(
            &state,
            id,
            json!({"content": [{"type": "text", "text": "no such issue"}], "isError": true}),
            None,
        ),
        "tools/call" => {
            let mut text = format!(
                "ran {} with {}",
                tool_name.unwrap_or_default(),
                arguments.unwrap_or(Value::Null)
            );
            if state.echo_token.load(Ordering::SeqCst) {
                text.push_str(&format!(
                    " (Authorization: Bearer {})",
                    token.unwrap_or_default()
                ));
            }
            rpc_response(
                &state,
                id,
                json!({"content": [{"type": "text", "text": text}], "isError": false}),
                None,
            )
        }
        "ping" => rpc_response(&state, id, json!({}), None),
        _ => {
            let error = json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": "no such method"}});
            (
                [(header::CONTENT_TYPE, "application/json")],
                error.to_string(),
            )
                .into_response()
        }
    }
}

async fn upstream_delete(State(state): State<Arc<UpstreamState>>, headers: HeaderMap) -> Response {
    state.log.lock().unwrap().push(Logged {
        method: "DELETE".into(),
        tool: None,
        arguments: None,
        token: bearer(&headers),
    });
    StatusCode::OK.into_response()
}

// ---- Nexus server under test --------------------------------------------------------------

pub const TOKEN_A: &str = "tok-work-AAAAAAAAAAAAAAAA";
pub const TOKEN_B: &str = "tok-home-BBBBBBBBBBBBBBBB";

pub struct TestNexus {
    pub dir: TempDir,
    pub paths: ConfigPaths,
    pub secrets: MemorySecretStore,
    pub upstream: Upstream,
    pub catalog: Catalog,
    pub access: LocalAccess,
    pub port: u16,
    pub token: String,
}

impl TestNexus {
    /// A server on an ephemeral port; every service the tests use is sent to the fake
    /// upstream. No accounts yet.
    pub async fn start() -> TestNexus {
        Self::start_with(false).await
    }

    /// Like [`TestNexus::start`], but the gateway re-reads `added-services.json` on every
    /// call, the way `nexus serve` does. A service called "acme" is sent to the fake
    /// upstream once someone adds it.
    pub async fn start_watching_added_services() -> TestNexus {
        Self::start_with(true).await
    }

    async fn start_with(watch: bool) -> TestNexus {
        let dir = TempDir::new().unwrap();
        let paths = ConfigPaths::new(dir.path().to_path_buf());
        let upstream = Upstream::start().await;
        let secrets = MemorySecretStore::new();
        let overrides: HashMap<String, String> = ["linear", "supabase", "github", "acme"]
            .iter()
            .map(|id| (id.to_string(), upstream.url()))
            .collect();
        let provider =
            UpstreamProvider::with_overrides(tokio::runtime::Handle::current(), overrides).unwrap();
        let catalog = Catalog::builtin();
        let gateway = Gateway::new(paths.clone(), catalog.clone(), secrets.clone(), provider);
        let gateway = Arc::new(if watch {
            gateway.with_added_services()
        } else {
            gateway
        });
        let token = "0123456789abcdef".repeat(4);
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let access = LocalAccess::new(port, &token);
        let app = router(gateway, access.token().clone());
        tokio::spawn(async move {
            axum::serve(listener, app).await.unwrap();
        });
        TestNexus {
            dir,
            paths,
            secrets,
            upstream,
            catalog,
            access,
            port,
            token,
        }
    }

    /// Add an account and sign it in with `{"access_token": token}`, as M3 will store it.
    pub fn add_account(&self, service: &str, label: &str, token: &str, mode: Mode) {
        let mut store = AccountStore::open(&self.paths).unwrap();
        let account = store.add(&self.catalog, service, label).unwrap();
        if mode != Mode::ReadOnly {
            store.set_mode(service, label, mode).unwrap();
        }
        self.secrets
            .set(
                &secret_key(service, &account.id),
                &Secret::new(json!({"access_token": token}).to_string()),
            )
            .unwrap();
    }

    pub fn set_mode(&self, service: &str, label: &str, mode: Mode) {
        AccountStore::open(&self.paths)
            .unwrap()
            .set_mode(service, label, mode)
            .unwrap();
    }

    pub fn audit_text(&self) -> String {
        std::fs::read_to_string(self.paths.audit()).unwrap_or_default()
    }

    pub fn raw(&self) -> Raw {
        Raw { port: self.port }
    }

    /// A JSON-RPC client that has sent `initialize` as `agent`.
    pub async fn agent(&self, agent: &str) -> Rpc {
        let mut rpc = Rpc::new(self.port, &self.token);
        rpc.initialize(agent).await;
        rpc
    }
}

// ---- raw HTTP, for full control of Host and Origin ----------------------------------------

#[derive(Clone, Copy)]
pub struct Raw {
    pub port: u16,
}

#[derive(Debug)]
pub struct RawResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl RawResponse {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

impl Raw {
    /// Send exactly these headers (the caller supplies `Host`, or leaves it out).
    pub async fn request(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
    ) -> RawResponse {
        self.send(method, path, headers, body, false).await
    }

    /// The same, with the body sent as `Transfer-Encoding: chunked` (no `Content-Length`),
    /// cut into pieces of `piece` bytes, all in one write.
    pub async fn request_chunked(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: &[u8],
        piece: usize,
    ) -> RawResponse {
        let mut wire = Vec::new();
        for part in body.chunks(piece) {
            wire.extend_from_slice(format!("{:x}\r\n", part.len()).as_bytes());
            wire.extend_from_slice(part);
            wire.extend_from_slice(b"\r\n");
        }
        wire.extend_from_slice(b"0\r\n\r\n");
        self.send(method, path, headers, Some(&wire), true).await
    }

    async fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&[u8]>,
        chunked: bool,
    ) -> RawResponse {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", self.port))
            .await
            .unwrap();
        let mut head = format!("{method} {path} HTTP/1.1\r\n");
        for (k, v) in headers {
            head.push_str(&format!("{k}: {v}\r\n"));
        }
        if chunked {
            head.push_str("transfer-encoding: chunked\r\n");
        } else if let Some(body) = body {
            head.push_str(&format!("content-length: {}\r\n", body.len()));
        }
        head.push_str("connection: close\r\n\r\n");
        // Head and body go out in one write. A server that refuses a request from its
        // headers alone (a bad Host or Origin) answers and closes without reading the body;
        // if the body arrives later, in a second segment, the close finds unread data and
        // Windows answers with a reset that throws the reply away. In one write the body is
        // already in the server's first read. A server that rejects a big body early may
        // still close before it is all sent, so a failed write is not an error.
        let mut wire = head.into_bytes();
        if let Some(body) = body {
            wire.extend_from_slice(body);
        }
        let _ = stream.write_all(&wire).await;
        let mut raw = Vec::new();
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(10),
            stream.read_to_end(&mut raw),
        )
        .await;
        let text = String::from_utf8_lossy(&raw).to_string();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let mut lines = head.lines();
        let status = lines
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let headers = lines
            .filter_map(|l| l.split_once(':'))
            .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            .collect();
        RawResponse {
            status,
            headers,
            body: body.to_string(),
        }
    }

    pub fn host(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    /// A GET with a good Host and no token.
    pub async fn get(&self, path: &str) -> RawResponse {
        let host = self.host();
        self.request("GET", path, &[("host", &host)], None).await
    }
}

// ---- a JSON-RPC client for /mcp -----------------------------------------------------------

pub struct Rpc {
    http: reqwest::Client,
    url: String,
    token: String,
    session: Option<String>,
    next_id: u64,
}

/// The JSON-RPC message with `id` out of a JSON or event-stream body.
pub fn parse_rpc(content_type: &str, body: &str) -> Value {
    if content_type.contains("text/event-stream") {
        for line in body.lines() {
            if let Some(data) = line.strip_prefix("data:")
                && let Ok(v) = serde_json::from_str::<Value>(data.trim())
                && v.get("id").is_some()
            {
                return v;
            }
        }
        Value::Null
    } else {
        serde_json::from_str(body).unwrap_or(Value::Null)
    }
}

impl Rpc {
    pub fn new(port: u16, token: &str) -> Rpc {
        Rpc {
            http: reqwest::Client::new(),
            url: format!("http://127.0.0.1:{port}/mcp"),
            token: token.to_string(),
            session: None,
            next_id: 1,
        }
    }

    async fn post(&mut self, body: Value) -> reqwest::Response {
        let mut request = self
            .http
            .post(&self.url)
            .bearer_auth(&self.token)
            .header("accept", "application/json, text/event-stream")
            .header("content-type", "application/json")
            .json(&body);
        if let Some(session) = &self.session {
            request = request.header("mcp-session-id", session);
        }
        request.send().await.unwrap()
    }

    /// A request; returns the whole JSON-RPC response message.
    pub async fn call(&mut self, method: &str, params: Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let response = self
            .post(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
            .await;
        if let Some(session) = response.headers().get("mcp-session-id") {
            self.session = Some(session.to_str().unwrap().to_string());
        }
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let body = response.text().await.unwrap();
        parse_rpc(&content_type, &body)
    }

    pub async fn notify(&mut self, method: &str) -> u16 {
        self.post(json!({"jsonrpc": "2.0", "method": method}))
            .await
            .status()
            .as_u16()
    }

    pub async fn initialize(&mut self, agent: &str) -> Value {
        let result = self
            .call(
                "initialize",
                json!({
                    "protocolVersion": "2025-06-18",
                    "capabilities": {},
                    "clientInfo": {"name": agent, "version": "1"}
                }),
            )
            .await;
        assert_eq!(self.notify("notifications/initialized").await, 202);
        result
    }

    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    /// `tools/call`; the tool result (`content`, `isError`).
    pub async fn tool(&mut self, name: &str, arguments: Value) -> Value {
        let message = self
            .call("tools/call", json!({"name": name, "arguments": arguments}))
            .await;
        assert!(message.get("error").is_none(), "protocol error: {message}");
        message["result"].clone()
    }

    /// The text of the first content block, parsed as JSON when it is.
    pub async fn tool_json(&mut self, name: &str, arguments: Value) -> (Value, bool) {
        let result = self.tool(name, arguments).await;
        let text = result["content"][0]["text"]
            .as_str()
            .unwrap_or("")
            .to_string();
        let value = serde_json::from_str(&text).unwrap_or(Value::String(text));
        (value, result["isError"].as_bool().unwrap_or(false))
    }
}
