//! [`AuthClient`]: the entry point the app calls.
//!
//! One client holds the HTTP client, the address policy and the timing. It is cheap to
//! clone. A production client ([`AuthClient::new`]) talks https only to public hosts;
//! [`AuthClient::with_overrides`] is for tests and names exactly what else is allowed.

use std::sync::Arc;

use nexus_core::catalog::{NativeProvider, Service, ServiceKind};

use crate::error::AuthError;
use crate::http::{Http, Timing};
use crate::policy::EndpointPolicy;

pub const GITHUB_DEVICE_CODE_URL: &str = "https://github.com/login/device/code";
pub const GITHUB_TOKEN_URL: &str = "https://github.com/login/oauth/access_token";

/// GitHub's device-flow addresses.
#[derive(Debug, Clone)]
pub struct GithubEndpoints {
    pub device_code_url: String,
    pub token_url: String,
}

impl Default for GithubEndpoints {
    fn default() -> Self {
        GithubEndpoints {
            device_code_url: GITHUB_DEVICE_CODE_URL.to_string(),
            token_url: GITHUB_TOKEN_URL.to_string(),
        }
    }
}

/// Supabase's sign-in, as the current app uses it (copied from `src-tauri/src/lib.rs`):
/// fixed addresses, so no discovery, then the same PKCE, registration, exchange and refresh
/// as every other service. Which scopes the hosted MCP server needs for each allowlisted
/// tool could not be checked without an account (see `docs/m3-manual-test.md`).
#[derive(Debug, Clone)]
pub struct SupabaseEndpoints {
    pub authorization: String,
    pub token: String,
    pub registration: String,
    /// The `resource` the token is for: the MCP server.
    pub resource: String,
    pub scope: String,
}

impl Default for SupabaseEndpoints {
    fn default() -> Self {
        SupabaseEndpoints {
            authorization: "https://api.supabase.com/v1/oauth/authorize".to_string(),
            token: "https://api.supabase.com/v1/oauth/token".to_string(),
            registration: "https://api.supabase.com/platform/oauth/apps/register".to_string(),
            resource: "https://mcp.supabase.com/mcp".to_string(),
            scope: "organizations:read projects:read database:read".to_string(),
        }
    }
}

/// What a test may change. Set in code only; nothing reads it from a file or the
/// environment.
#[derive(Debug, Clone, Default)]
pub struct Overrides {
    /// `scheme://host:port` of fake servers that may be used over plain http.
    pub http_origins: Vec<String>,
    pub supabase: Option<SupabaseEndpoints>,
    pub github: Option<GithubEndpoints>,
    pub timing: Option<Timing>,
}

pub(crate) struct Inner {
    pub http: Http,
    pub policy: EndpointPolicy,
    pub timing: Timing,
    pub supabase: SupabaseEndpoints,
    pub github: GithubEndpoints,
}

#[derive(Clone)]
pub struct AuthClient {
    pub(crate) inner: Arc<Inner>,
}

/// How a service is signed in to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInKind {
    /// Open the sign-in page in a browser and wait for it to come back.
    Browser,
    /// Show a short code to type in at the provider (GitHub).
    DeviceCode,
}

/// How to sign in to `service`, or `None` when it has no address Nexus will contact.
pub fn sign_in_kind(service: &Service) -> Option<SignInKind> {
    match &service.kind {
        ServiceKind::Native(NativeProvider::Github) => Some(SignInKind::DeviceCode),
        ServiceKind::Native(NativeProvider::Supabase) | ServiceKind::Remote { .. } => {
            Some(SignInKind::Browser)
        }
        ServiceKind::NoAddress => None,
    }
}

impl AuthClient {
    /// The production client: https only, public hosts only, no redirects.
    pub fn new() -> Result<AuthClient, AuthError> {
        Self::build(Overrides::default())
    }

    /// A client that also allows the named fake servers over plain http, and fixed
    /// addresses for Supabase and GitHub. For tests and local development.
    pub fn with_overrides(overrides: Overrides) -> Result<AuthClient, AuthError> {
        Self::build(overrides)
    }

    fn build(overrides: Overrides) -> Result<AuthClient, AuthError> {
        let timing = overrides.timing.unwrap_or_default();
        let plain = !overrides.http_origins.is_empty();
        Ok(AuthClient {
            inner: Arc::new(Inner {
                http: Http::new(&timing, !plain)?,
                policy: EndpointPolicy::with_loopback_origins(overrides.http_origins),
                timing,
                supabase: overrides.supabase.unwrap_or_default(),
                github: overrides.github.unwrap_or_default(),
            }),
        })
    }

    pub(crate) fn http(&self) -> &Http {
        &self.inner.http
    }

    pub(crate) fn policy(&self) -> &EndpointPolicy {
        &self.inner.policy
    }

    pub(crate) fn timing(&self) -> &Timing {
        &self.inner.timing
    }
}
