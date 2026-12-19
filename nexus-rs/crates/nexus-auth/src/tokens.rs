//! The stored sign-in record, and how a token response becomes one.
//!
//! One JSON shape for every flow (generic OAuth, Supabase, GitHub), stored in the keychain
//! under `account:<service>:<account_id>`:
//!
//! ```json
//! {"access_token":"…","refresh_token":"…","expires_at":1760000000,
//!  "token_endpoint":"https://…","revocation_endpoint":"https://…","client_id":"…",
//!  "auth_method":"none","resource":"https://…","scope":"…"}
//! ```
//!
//! The snake_case names are what `nexus-mcp`'s `bearer_token` reads. `TokenSet` has no
//! `Debug` and no `Display` on purpose, so a stray `{:?}` cannot print a token.

use std::time::{SystemTime, UNIX_EPOCH};

use nexus_core::secrets::Secret;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::error::AuthError;

/// Refresh this long before the access token actually expires.
pub const REFRESH_MARGIN_SECS: u64 = 120;
/// No access token lives longer than this here. A provider's absurd `expires_in` (up to
/// `u64::MAX`) is clamped instead of overflowing.
const MAX_LIFETIME_SECS: u64 = 10 * 365 * 24 * 3600;
const MAX_TOKEN_CHARS: usize = 16 * 1024;

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// How the client proves itself at the token endpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    #[default]
    None,
    Basic,
    Post,
}

impl AuthMethod {
    pub fn as_str(self) -> &'static str {
        match self {
            AuthMethod::None => "none",
            AuthMethod::Basic => "client_secret_basic",
            AuthMethod::Post => "client_secret_post",
        }
    }
}

/// Everything needed to call a service now and to renew the sign-in later.
#[derive(Clone, Serialize, Deserialize)]
pub struct TokenSet {
    access_token: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    refresh_token: Option<String>,
    /// Unix seconds; `None` when the provider gave no lifetime.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expires_at: Option<u64>,
    token_endpoint: String,
    /// RFC 7009 revocation address from the service's metadata, kept so removing the
    /// account can ask the provider to revoke. Checked again before it is used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    revocation_endpoint: Option<String>,
    client_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    client_secret: Option<String>,
    #[serde(default)]
    auth_method: AuthMethod,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    resource: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    scope: Option<String>,
}

/// What a token response needs to know to build the record. Holds a client secret, so no
/// `Debug`.
#[derive(Clone)]
pub(crate) struct TokenContext {
    pub token_endpoint: String,
    pub revocation_endpoint: Option<String>,
    pub client_id: String,
    pub client_secret: Option<String>,
    pub auth_method: AuthMethod,
    pub resource: Option<String>,
    pub scope: Option<String>,
    pub previous_refresh_token: Option<String>,
}

impl TokenSet {
    /// The record as the keychain stores it.
    pub fn to_secret(&self) -> Secret {
        Secret::new(serde_json::to_string(self).unwrap_or_default())
    }

    /// `None` for anything that is not a token record (a bare key, damaged data).
    pub fn from_secret(secret: &Secret) -> Option<TokenSet> {
        let set: TokenSet = serde_json::from_str(secret.expose()).ok()?;
        (!set.access_token.is_empty()).then_some(set)
    }

    pub fn expires_at(&self) -> Option<u64> {
        self.expires_at
    }

    pub fn scope(&self) -> Option<&str> {
        self.scope.as_deref()
    }

    pub fn resource(&self) -> Option<&str> {
        self.resource.as_deref()
    }

    pub fn token_endpoint(&self) -> &str {
        &self.token_endpoint
    }

    pub fn revocation_endpoint(&self) -> Option<&str> {
        self.revocation_endpoint.as_deref()
    }

    pub fn can_refresh(&self) -> bool {
        self.refresh_token.is_some()
    }

    /// True when it can be renewed and is within the margin of expiring (or expired).
    pub fn needs_refresh(&self, now: u64) -> bool {
        match (self.expires_at, &self.refresh_token) {
            (Some(at), Some(_)) => now.saturating_add(REFRESH_MARGIN_SECS) >= at,
            _ => false,
        }
    }

    pub(crate) fn refresh_token(&self) -> Option<&str> {
        self.refresh_token.as_deref()
    }

    pub(crate) fn access_token(&self) -> &str {
        &self.access_token
    }

    pub(crate) fn context(&self) -> TokenContext {
        TokenContext {
            token_endpoint: self.token_endpoint.clone(),
            revocation_endpoint: self.revocation_endpoint.clone(),
            client_id: self.client_id.clone(),
            client_secret: self.client_secret.clone(),
            auth_method: self.auth_method,
            resource: self.resource.clone(),
            scope: self.scope.clone(),
            previous_refresh_token: self.refresh_token.clone(),
        }
    }
}

/// `now + secs`, with `secs` clamped so the sum cannot overflow.
pub(crate) fn expiry(now: u64, secs: u64) -> u64 {
    now.saturating_add(secs.min(MAX_LIFETIME_SECS))
}

/// `expires_in` as seconds: a whole number, a non-negative float, or a numeric string.
fn lifetime_secs(value: &Value) -> Option<u64> {
    match value {
        Value::Number(n) => n.as_u64().or_else(|| {
            let f = n.as_f64()?;
            (f.is_finite() && f >= 0.0).then_some(f.min(MAX_LIFETIME_SECS as f64) as u64)
        }),
        Value::String(s) => s.trim().parse::<u64>().ok(),
        _ => None,
    }
}

fn clean_token(value: Option<&Value>) -> Option<String> {
    let token = value?.as_str()?;
    let ok = !token.is_empty()
        && token.chars().count() <= MAX_TOKEN_CHARS
        && !token.chars().any(char::is_control);
    ok.then(|| token.to_string())
}

/// Why a token endpoint answer was not a sign-in. `Rejected` means the provider refused
/// the grant itself (the user must sign in again); the rest are not that.
pub(crate) enum TokenFailure {
    Rejected,
    Other(AuthError),
}

/// Error codes that mean "this grant or client is no longer accepted".
fn is_rejection(code: &str) -> bool {
    matches!(
        code,
        "invalid_grant"
            | "bad_refresh_token"
            | "invalid_client"
            | "unauthorized_client"
            // GitHub's answer when a refresh needs a client secret that Nexus does not have:
            // retrying cannot help, so the user is told to sign in again (manual test D).
            | "incorrect_client_credentials"
    )
}

/// Turn a token endpoint's HTTP status and body into a record. GitHub reports failures as
/// 200 answers with an `error` field, so the body is read either way.
pub(crate) fn parse_token_response(
    status: u16,
    body: &[u8],
    now: u64,
    ctx: &TokenContext,
) -> Result<TokenSet, TokenFailure> {
    let value: Option<Value> = serde_json::from_slice(body).ok();
    let error_code = value
        .as_ref()
        .and_then(|v| v.get("error"))
        .and_then(Value::as_str);
    let access_token = value
        .as_ref()
        .and_then(|v| v.get("access_token"))
        .and_then(|t| clean_token(Some(t)));
    let Some(value) = value.as_ref().filter(|_| (200..300).contains(&status)) else {
        return Err(match error_code {
            Some(code) if is_rejection(code) => TokenFailure::Rejected,
            _ => TokenFailure::Other(AuthError::Provider(
                "The service did not complete the sign-in. Try connecting again.".to_string(),
            )),
        });
    };
    let Some(access_token) = access_token else {
        return Err(match error_code {
            Some(code) if is_rejection(code) => TokenFailure::Rejected,
            _ => TokenFailure::Other(AuthError::Provider(
                "The service did not complete the sign-in. Try connecting again.".to_string(),
            )),
        });
    };
    if let Some(kind) = value.get("token_type").and_then(Value::as_str)
        && !kind.eq_ignore_ascii_case("bearer")
    {
        return Err(TokenFailure::Other(AuthError::Provider(
            "The service issued a kind of token Nexus does not use.".to_string(),
        )));
    }
    let refresh_token =
        clean_token(value.get("refresh_token")).or_else(|| ctx.previous_refresh_token.clone());
    let expires_at = value
        .get("expires_in")
        .and_then(lifetime_secs)
        .map(|secs| expiry(now, secs));
    let scope = value
        .get("scope")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control))
        .map(str::to_string)
        .or_else(|| ctx.scope.clone());
    Ok(TokenSet {
        access_token,
        refresh_token,
        expires_at,
        token_endpoint: ctx.token_endpoint.clone(),
        revocation_endpoint: ctx.revocation_endpoint.clone(),
        client_id: ctx.client_id.clone(),
        client_secret: ctx.client_secret.clone(),
        auth_method: ctx.auth_method,
        resource: ctx.resource.clone(),
        scope,
    })
}
