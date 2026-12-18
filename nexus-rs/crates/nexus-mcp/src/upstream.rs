//! The upstream client: forwards an allowed call to a service's own MCP server.
//!
//! [`UpstreamProvider`] is `nexus-core`'s [`Provider`]. Each call opens a fresh MCP session
//! to the service (so the tool list is always read again, never cached), sends the
//! account's access token as `Authorization: Bearer`, and closes the session. The token is
//! read from the [`Secret`] the gateway passes in and goes nowhere else: not into a log,
//! an error, or the result handed back to the agent (strings in the result that equal the
//! token are replaced).
//!
//! `Provider` is synchronous, so each method runs the async `rmcp` client with
//! `Handle::block_on`. The server calls the gateway from `spawn_blocking`, which is a thread
//! where that is allowed.

use std::collections::HashMap;
use std::error::Error as StdError;
use std::fmt::Display;
use std::future::Future;
use std::sync::Once;
use std::time::Duration;

use nexus_core::catalog::Service;
use nexus_core::gateway::{Provider, ProviderError};
use nexus_core::policy::ToolInfo;
use nexus_core::secrets::Secret;
use reqwest::redirect::Policy;
use rmcp::ServiceExt;
use rmcp::model::{CallToolRequestParams, ClientCapabilities, ClientConfig, Implementation};
use rmcp::service::ClientInitializeError;
use rmcp::transport::StreamableHttpClientTransport;
use rmcp::transport::streamable_http_client::{
    StreamableHttpClientTransportConfig, StreamableHttpError,
};
use serde_json::Value;
use tokio::runtime::Handle;

const CLIENT_NAME: &str = "nexus-guard";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const LIST_TIMEOUT: Duration = Duration::from_secs(30);
const CALL_TIMEOUT: Duration = Duration::from_secs(120);
const CLOSE_TIMEOUT: Duration = Duration::from_secs(3);
/// A tool result is read whole; this is the most one may be.
const MAX_RESULT_BYTES: usize = 16 * 1024 * 1024;

/// One line, at most `max` characters.
fn tidy(text: &str, max: usize) -> String {
    let one_line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if one_line.chars().count() <= max {
        one_line
    } else {
        one_line.chars().take(max).collect::<String>() + "…"
    }
}

fn install_crypto_provider() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // Another provider already installed in this process is fine. `ring` is used rather
        // than aws-lc-rs so no build needs NASM or CMake on Windows.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// The bearer value for a stored credential: the `access_token` of the token JSON, or the
/// whole value when it is a bare token (a pasted key, a GitHub token). Never logged.
pub fn bearer_token(credential: &Secret) -> Result<String, ProviderError> {
    let raw = credential.expose().trim();
    let token = match serde_json::from_str::<Value>(raw) {
        Ok(Value::Object(map)) => map
            .get("access_token")
            .and_then(Value::as_str)
            .map(str::to_string),
        Ok(_) | Err(_) => Some(raw.to_string()),
    };
    match token {
        Some(t) if !t.trim().is_empty() && !t.contains(['\r', '\n']) => Ok(t.trim().to_string()),
        _ => Err(ProviderError::Failed(
            "The saved sign-in has no usable access token. Ask the user to sign in to the account again in Nexus."
                .to_string(),
        )),
    }
}

/// Replace, in every string of `value`, anything the credential would reveal.
fn redact_value(credential: &Secret, value: &mut Value) {
    match value {
        Value::String(text) => {
            let clean = credential.redact(text);
            if clean != *text {
                *text = clean;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| redact_value(credential, v)),
        Value::Object(map) => map.values_mut().for_each(|v| redact_value(credential, v)),
        _ => {}
    }
}

pub struct UpstreamProvider {
    handle: Handle,
    client: reqwest::Client,
    /// Service id to address. Set in code only (tests, local development); a production
    /// provider has none and every address comes from the catalog and must be https.
    overrides: HashMap<String, String>,
}

impl UpstreamProvider {
    /// The production provider: https only, no redirects (a redirect would carry the
    /// token somewhere the catalog never named), timeouts on every connection.
    pub fn new(handle: Handle) -> Result<Self, String> {
        Self::build(handle, HashMap::new(), true)
    }

    /// A provider that sends the given services to the given addresses, https or not. For
    /// tests and local development; nothing reads these from a file or the environment.
    pub fn with_overrides(
        handle: Handle,
        overrides: HashMap<String, String>,
    ) -> Result<Self, String> {
        Self::build(handle, overrides, false)
    }

    fn build(
        handle: Handle,
        overrides: HashMap<String, String>,
        https_only: bool,
    ) -> Result<Self, String> {
        install_crypto_provider();
        let client = reqwest::Client::builder()
            .redirect(Policy::none())
            .https_only(https_only)
            .connect_timeout(CONNECT_TIMEOUT)
            .read_timeout(CALL_TIMEOUT)
            .user_agent(format!("{CLIENT_NAME}/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|e| format!("Nexus could not set up its network client: {e}"))?;
        Ok(UpstreamProvider {
            handle,
            client,
            overrides,
        })
    }

    fn address(&self, service: &Service) -> Result<String, ProviderError> {
        if let Some(url) = self.overrides.get(&service.id) {
            return Ok(url.clone());
        }
        service.upstream_url().map(str::to_string).ok_or_else(|| {
            ProviderError::Failed(format!(
                "{} has no address Nexus can contact.",
                service.name
            ))
        })
    }

    /// One session: connect, run `work`, close. Errors become `ProviderError` with the
    /// credential removed.
    fn session<T, F, Fut>(
        &self,
        service: &Service,
        credential: &Secret,
        limit: Duration,
        work: F,
    ) -> Result<T, ProviderError>
    where
        F: FnOnce(rmcp::service::RunningService<rmcp::RoleClient, ClientConfig>) -> Fut,
        Fut: Future<
            Output = (
                rmcp::service::RunningService<rmcp::RoleClient, ClientConfig>,
                Result<T, ProviderError>,
            ),
        >,
    {
        let url = self.address(service)?;
        let token = bearer_token(credential)?;
        let client = self.client.clone();
        let outcome = self.handle.block_on(async move {
            let transport = StreamableHttpClientTransport::with_client(
                client,
                StreamableHttpClientTransportConfig::with_uri(url).auth_header(token),
            );
            let info = ClientConfig::new(
                ClientCapabilities::default(),
                Implementation::new(CLIENT_NAME, env!("CARGO_PKG_VERSION")),
            );
            let run = async {
                let running = info.serve(transport).await.map_err(|e| classify(&e))?;
                let (mut running, result) = work(running).await;
                let _ = tokio::time::timeout(CLOSE_TIMEOUT, running.close()).await;
                result
            };
            match tokio::time::timeout(limit, run).await {
                Ok(result) => result,
                Err(_) => Err(ProviderError::Failed(format!(
                    "{} did not answer in time.",
                    service.name
                ))),
            }
        });
        outcome.map_err(|e| match e {
            ProviderError::Failed(message) => {
                ProviderError::Failed(credential.redact(&tidy(&message, 500)))
            }
            other => other,
        })
    }
}

impl Provider for UpstreamProvider {
    fn list_tools(
        &self,
        service: &Service,
        credential: &Secret,
    ) -> Result<Vec<ToolInfo>, ProviderError> {
        self.session(service, credential, LIST_TIMEOUT, |running| async move {
            let result = running
                .list_all_tools()
                .await
                .map_err(|e| classify(&e))
                .map(|tools| {
                    tools
                        .iter()
                        .filter_map(|tool| {
                            serde_json::to_value(tool)
                                .ok()
                                .and_then(|v| ToolInfo::from_json(&v))
                        })
                        .collect::<Vec<_>>()
                });
            (running, result)
        })
    }

    fn call_tool(
        &self,
        service: &Service,
        credential: &Secret,
        tool: &str,
        arguments: &Value,
    ) -> Result<Value, ProviderError> {
        let name = tool.to_string();
        let arguments = arguments.as_object().cloned();
        let secret = credential.clone();
        self.session(
            service,
            credential,
            CALL_TIMEOUT,
            move |running| async move {
                let mut params = CallToolRequestParams::new(name);
                if let Some(arguments) = arguments {
                    params = params.with_arguments(arguments);
                }
                let result = running
                    .call_tool(params)
                    .await
                    .map_err(|e| classify(&e))
                    .and_then(|result| {
                        let text = serde_json::to_vec(&result).map_err(|_| {
                            ProviderError::Failed(
                                "The service sent a result Nexus could not read.".into(),
                            )
                        })?;
                        if text.len() > MAX_RESULT_BYTES {
                            return Err(ProviderError::Failed(
                                "The service's result was too large.".into(),
                            ));
                        }
                        let mut value: Value = serde_json::from_slice(&text).map_err(|_| {
                            ProviderError::Failed(
                                "The service sent a result Nexus could not read.".into(),
                            )
                        })?;
                        redact_value(&secret, &mut value);
                        Ok(value)
                    });
                (running, result)
            },
        )
    }
}

/// Turn a client error into a provider error. A 401 from the service means it rejected the
/// stored sign-in; everything else is a failure with a short, plain message.
fn classify<E: StdError + Display + 'static>(error: &E) -> ProviderError {
    let error: &(dyn StdError + 'static) = error;
    if rejected_sign_in(error) {
        ProviderError::Unauthorized
    } else {
        ProviderError::Failed(format!("The service did not accept the request: {error}"))
    }
}

fn rejected_sign_in(error: &(dyn StdError + 'static)) -> bool {
    let mut current = Some(error);
    while let Some(e) = current {
        if let Some(http) = e.downcast_ref::<StreamableHttpError<reqwest::Error>>()
            && http_status_of(http) == Some(401)
        {
            return true;
        }
        // `initialize` failures keep their transport error in a field that is not a
        // `source()`, so look inside it by hand.
        if let Some(ClientInitializeError::TransportError { error, .. }) =
            e.downcast_ref::<ClientInitializeError>()
            && rejected_sign_in(error.error.as_ref())
        {
            return true;
        }
        current = e.source();
    }
    false
}

/// The HTTP status behind a transport error, when it has one.
fn http_status_of(error: &StreamableHttpError<reqwest::Error>) -> Option<u16> {
    match error {
        StreamableHttpError::AuthRequired(_) => Some(401),
        StreamableHttpError::Client(e) => e.status().map(|s| s.as_u16()),
        // A 401 with no `WWW-Authenticate` challenge arrives as text. A test pins this format,
        // so an `rmcp` upgrade that changes it fails loudly instead of losing `revoked`.
        StreamableHttpError::UnexpectedServerResponse(message)
            if message.starts_with("HTTP 401") =>
        {
            Some(401)
        }
        _ => None,
    }
}
