//! Which addresses Nexus will send a sign-in to.
//!
//! Every endpoint a service tells Nexus about (the issuer, the registration, authorization
//! and token endpoints) goes through here before anything is sent to it: https only, the
//! normal port, a host name that looks public (never an IP address, `localhost`, a name
//! with no dot or a private suffix such as `.local`), no user name or fragment. The
//! endpoints must also sit on the issuer's host, so a service cannot send the user to one
//! server and the token somewhere else.
//!
//! The check is on the shape of the name. It does not resolve DNS, so a name that points at
//! a private address (for example `127-0-0-1.nip.io`) passes. That is an accepted risk
//! (`SECURITY.md`): only the control panel can add a service, a sign-in is needed before
//! anything is sent, and `fits_address` in `nexus-core` stops a saved sign-in being
//! re-pointed.
//!
//! Tests that need a plain-http fake on 127.0.0.1 build the client with
//! [`AuthClient::with_overrides`](crate::AuthClient::with_overrides), which names exactly
//! the origins allowed over http. Nothing reads such a list from a file or the
//! environment, and a production client has none.

use nexus_core::catalog::is_safe_service_url;
use url::Url;

use crate::error::AuthError;

#[derive(Debug, Clone, Default)]
pub struct EndpointPolicy {
    /// `scheme://host:port` strings that are allowed even over plain http. Empty in
    /// production.
    loopback_origins: Vec<String>,
}

/// `scheme://host:port` of a URL, lowercase.
pub fn origin_of(url: &Url) -> String {
    format!(
        "{}://{}:{}",
        url.scheme(),
        url.host_str().unwrap_or("").to_ascii_lowercase(),
        url.port_or_known_default().unwrap_or(0)
    )
}

fn host_and_port(url: &Url) -> (String, u16) {
    (
        url.host_str().unwrap_or("").to_ascii_lowercase(),
        url.port_or_known_default().unwrap_or(0),
    )
}

impl EndpointPolicy {
    pub fn strict() -> Self {
        EndpointPolicy::default()
    }

    pub fn with_loopback_origins(origins: Vec<String>) -> Self {
        EndpointPolicy {
            loopback_origins: origins
                .into_iter()
                .map(|o| o.trim_end_matches('/').to_ascii_lowercase())
                .collect(),
        }
    }

    pub fn allows_plain_http(&self) -> bool {
        !self.loopback_origins.is_empty()
    }

    /// Parse `raw` and accept it only if Nexus may contact it. `what` names the address
    /// in the message ("token endpoint").
    pub fn check(&self, what: &str, raw: &str) -> Result<Url, AuthError> {
        let url = Url::parse(raw.trim())
            .map_err(|_| AuthError::Refused(format!("The {what} is not a valid address.")))?;
        if !url.username().is_empty() || url.password().is_some() || url.fragment().is_some() {
            return Err(AuthError::Refused(format!(
                "The {what} contains a user name, password or fragment, so Nexus did not use it."
            )));
        }
        if self.loopback_origins.contains(&origin_of(&url)) {
            return Ok(url);
        }
        if url.scheme() != "https" {
            return Err(AuthError::Refused(format!(
                "The {what} is not an https address, so Nexus did not use it."
            )));
        }
        if !is_safe_service_url(url.as_str()) {
            return Err(AuthError::Refused(format!(
                "The {what} is not a public https address on the normal port, so Nexus did not use it."
            )));
        }
        Ok(url)
    }

    /// `endpoint` must be on exactly the host and port of `issuer`.
    pub fn check_same_host(
        &self,
        what: &str,
        endpoint: &Url,
        issuer: &Url,
    ) -> Result<(), AuthError> {
        if host_and_port(endpoint) == host_and_port(issuer) {
            return Ok(());
        }
        Err(AuthError::Refused(format!(
            "The {what} is on {} but the sign-in server is {}, so Nexus did not use it.",
            endpoint.host_str().unwrap_or("another host"),
            issuer.host_str().unwrap_or("another host"),
        )))
    }
}

/// The address a service's sign-in is about: its MCP address without the query or fragment
/// (the native Supabase address carries `?read_only=true`, which is not part of its identity).
pub fn resource_url(upstream: &str) -> Result<Url, AuthError> {
    let mut url = Url::parse(upstream)
        .map_err(|_| AuthError::Refused("This service's address is not valid.".to_string()))?;
    url.set_query(None);
    url.set_fragment(None);
    Ok(url)
}

/// Is `advertised` (the `resource` a service's metadata names) this service? Same
/// scheme, host and port, and a path that is this service's path or a parent of it
/// (`https://mcp.example.com` covers `https://mcp.example.com/mcp`). The query is ignored.
pub fn resource_matches(service: &Url, advertised: &str) -> bool {
    // The rule lives in `nexus-core` so the gateway can apply the same one before a call.
    nexus_core::catalog::resource_matches(service, advertised)
}

/// The `resource_metadata="…"` address in a `WWW-Authenticate` challenge.
pub fn extract_resource_metadata(www_authenticate: &str) -> Option<String> {
    const KEY: &str = "resource_metadata=\"";
    let start = www_authenticate.find(KEY)? + KEY.len();
    let rest = &www_authenticate[start..];
    Some(rest[..rest.find('"')?].to_string())
}
