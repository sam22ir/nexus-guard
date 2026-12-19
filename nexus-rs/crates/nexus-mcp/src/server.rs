//! The local HTTP server: `GET /healthz` and the MCP endpoint `/mcp` (Streamable HTTP).
//!
//! Every request, on every route, first passes the guard: a `Host` that names this computer,
//! no `Origin`, and (except for `/healthz`) Nexus's bearer token. Only then does a route
//! see it. `/healthz` needs no token so the app and the login service can ask whether the
//! server is up; it says nothing else.

use std::future::Future;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use http_body_util::{BodyExt, LengthLimitError, Limited};
use nexus_core::gateway::{Gateway, Provider};
use nexus_core::secrets::SecretStore;
use rmcp::handler::server::ServerHandler;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ErrorData as McpError, Implementation,
    ListToolsResult, PaginatedRequestParams, ServerCapabilities, ServerConfig, Tool,
};
use rmcp::service::{RequestContext, RoleServer};
use rmcp::transport::streamable_http_server::session::local::LocalSessionManager;
use rmcp::transport::streamable_http_server::{StreamableHttpServerConfig, StreamableHttpService};
use serde_json::json;

use crate::local::{AccessToken, bearer_of, check_local_request};
use crate::surface;

/// The most a request body may be.
pub const MAX_BODY_BYTES: usize = 1024 * 1024;

/// The MCP side: three tools in `tools/list`, a few more names callable, all through one
/// gateway.
pub struct NexusServer<S: SecretStore + 'static, P: Provider + 'static> {
    gateway: Arc<Gateway<S, P>>,
}

impl<S: SecretStore + 'static, P: Provider + 'static> NexusServer<S, P> {
    pub fn new(gateway: Arc<Gateway<S, P>>) -> Self {
        NexusServer { gateway }
    }
}

/// An agent's name for the audit log: what it called itself at `initialize`, cleaned.
fn agent_name(context: &RequestContext<RoleServer>) -> String {
    // `client_info` reads the name a 2026-07-28 request carries in `_meta` and, for the older
    // protocol versions, the one given at `initialize`.
    let raw = context
        .client_info()
        .map(|info| info.name)
        .unwrap_or_default();
    let clean: String = raw
        .chars()
        .filter(|c| !c.is_control())
        .take(64)
        .collect::<String>()
        .trim()
        .to_string();
    if clean.is_empty() {
        "unknown agent".to_string()
    } else {
        clean
    }
}

impl<S: SecretStore + 'static, P: Provider + 'static> ServerHandler for NexusServer<S, P> {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("nexus", env!("CARGO_PKG_VERSION")))
            .with_instructions(surface::INSTRUCTIONS)
    }

    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, McpError> {
        let tools: Vec<Tool> = surface::tool_definitions()
            .into_iter()
            .filter_map(|definition| serde_json::from_value(definition).ok())
            .collect();
        Ok(ListToolsResult::with_all_items(tools))
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, McpError> {
        let agent = agent_name(&context);
        let gateway = Arc::clone(&self.gateway);
        let name = request.name.to_string();
        let arguments = request.arguments;
        let outcome = tokio::task::spawn_blocking(move || {
            surface::call(&gateway, &agent, &name, arguments.as_ref())
        })
        .await
        .map_err(|_| McpError::internal_error("Nexus could not run this call.", None))?;
        let Some(result) = outcome else {
            return Err(McpError::invalid_params(
                format!("Nexus has no tool called '{}'.", request.name),
                None,
            ));
        };
        let result: CallToolResult = serde_json::from_value(result).unwrap_or_else(|_| {
            CallToolResult::error(vec![rmcp::model::ContentBlock::text(
                "Nexus could not read the service's result.",
            )])
        });
        Ok(CallToolResponse::Complete(result))
    }
}

fn reply(status: StatusCode, error: &str) -> Response {
    (status, axum::Json(json!({"ok": false, "error": error}))).into_response()
}

#[derive(Clone)]
struct Guard {
    token: AccessToken,
}

/// Host, Origin and token checks, before any route runs. Also caps the body.
async fn guard(State(guard): State<Guard>, request: Request, next: Next) -> Response {
    if let Err(reason) = check_local_request(request.headers()) {
        return reply(StatusCode::FORBIDDEN, reason);
    }
    let health = request.method() == Method::GET && request.uri().path() == "/healthz";
    if !health {
        let presented = request
            .headers()
            .get(header::AUTHORIZATION)
            .and_then(|v| v.to_str().ok())
            .and_then(bearer_of);
        if !presented.is_some_and(|t| guard.token.matches(t)) {
            let mut response = reply(
                StatusCode::UNAUTHORIZED,
                "Nexus needs its access token. Reconnect this agent from Nexus.",
            );
            response.headers_mut().insert(
                header::WWW_AUTHENTICATE,
                HeaderValue::from_static("Bearer realm=\"nexus\""),
            );
            return response;
        }
    }
    let too_big = request
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        .is_some_and(|n| n > MAX_BODY_BYTES);
    if too_big {
        return reply(StatusCode::PAYLOAD_TOO_LARGE, "The request is too large.");
    }
    // A body with no (or a false) length, such as a chunked one, is read here up to the cap
    // and refused with the same 413 when it goes over. (Left to the route, the cut-off
    // surfaced as a 500.) MCP requests are small JSON, so reading one whole is fine.
    let (parts, body) = request.into_parts();
    let collected = match Limited::new(body, MAX_BODY_BYTES).collect().await {
        Ok(collected) => collected,
        Err(error) if error.downcast_ref::<LengthLimitError>().is_some() => {
            return reply(StatusCode::PAYLOAD_TOO_LARGE, "The request is too large.");
        }
        Err(_) => return reply(StatusCode::BAD_REQUEST, "The request could not be read."),
    };
    next.run(Request::from_parts(parts, Body::from(collected.to_bytes())))
        .await
}

async fn healthz() -> Response {
    axum::Json(json!({"ok": true, "service": "nexus-http", "transport": "streamable-http"}))
        .into_response()
}

async fn not_found() -> Response {
    reply(StatusCode::NOT_FOUND, "Not found.")
}

/// The whole HTTP app for one gateway.
pub fn router<S: SecretStore + 'static, P: Provider + 'static>(
    gateway: Arc<Gateway<S, P>>,
    token: AccessToken,
) -> Router {
    // Sessions let the server know which agent is calling (its `initialize` name goes to the
    // audit log) and are dropped by the session manager after a while idle.
    let config = StreamableHttpServerConfig::default().with_legacy_session_mode(true);
    let mcp = StreamableHttpService::new(
        move || Ok(NexusServer::new(Arc::clone(&gateway))),
        Arc::new(LocalSessionManager::default()),
        config,
    );
    Router::new()
        .route("/healthz", get(healthz))
        .route_service("/mcp", mcp)
        .fallback(not_found)
        .layer(middleware::from_fn_with_state(Guard { token }, guard))
}

/// Serve on an already-bound listener until `shutdown` completes.
pub async fn serve<S: SecretStore + 'static, P: Provider + 'static>(
    listener: tokio::net::TcpListener,
    gateway: Arc<Gateway<S, P>>,
    token: AccessToken,
    shutdown: impl Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    axum::serve(listener, router(gateway, token))
        .with_graceful_shutdown(shutdown)
        .await
}
