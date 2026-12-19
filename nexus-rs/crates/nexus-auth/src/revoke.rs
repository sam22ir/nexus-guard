//! Asking the provider to revoke a token (RFC 7009) when an account is removed.
//!
//! Best effort, one short try, no retry: removing an account has already deleted the
//! keychain entry by the time this runs, and a provider that is down must not slow or
//! block it. The answer is one of four plain outcomes; nothing here returns a token, a
//! response body or an address in text, so no error, log or audit line can carry one.
//!
//! The address comes from the token record (stored at sign-in from the service's own
//! metadata) and is checked again here, like the token address before a refresh: https,
//! a public host, and the same host as the record's token address. A redirect is an
//! error and nothing is sent on.

use nexus_core::catalog::{Service, ServiceKind};

use crate::client::AuthClient;
use crate::error::AuthError;
use crate::tokens::{AuthMethod, TokenSet};

/// How asking the provider to revoke a token ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevokeOutcome {
    /// The provider said it revoked the token (a 2xx answer).
    Revoked,
    /// Nothing to ask: this provider does not advertise a revocation address (or, for
    /// GitHub and Supabase, Nexus has none to use).
    NotOffered,
    /// The provider did not answer in time, could not be reached, or had a server error.
    NoAnswer,
    /// Nothing was sent, or the provider refused: the saved address failed its checks, it
    /// tried to redirect, or it answered with an error such as 400 or 401. The token may
    /// still be valid at the provider.
    Refused,
}

impl AuthClient {
    /// Ask the provider to revoke this sign-in: the refresh token if there is one, else
    /// the access token. Never fails and never retries; see [`RevokeOutcome`].
    pub async fn revoke(&self, service: &Service, tokens: &TokenSet) -> RevokeOutcome {
        // GitHub's revoke calls need the app's client secret, which a public device-flow
        // client does not have, and Supabase advertises no revocation endpoint. Both are
        // fixed services, so a stored address on one of them is not trusted.
        if matches!(service.kind, ServiceKind::Native(_)) {
            return RevokeOutcome::NotOffered;
        }
        let Some(raw) = tokens.revocation_endpoint() else {
            return RevokeOutcome::NotOffered;
        };
        let checked = self
            .policy()
            .check("revocation address", raw)
            .and_then(|endpoint| {
                let token_endpoint = self
                    .policy()
                    .check("token address", tokens.token_endpoint())?;
                self.policy()
                    .check_same_host("revocation address", &endpoint, &token_endpoint)?;
                Ok(endpoint)
            });
        let Ok(endpoint) = checked else {
            return RevokeOutcome::Refused;
        };

        let (token, hint) = match tokens.refresh_token() {
            Some(refresh) => (refresh, "refresh_token"),
            None => (tokens.access_token(), "access_token"),
        };
        let ctx = tokens.context();
        let mut form: Vec<(&str, &str)> = vec![
            ("token", token),
            ("token_type_hint", hint),
            ("client_id", ctx.client_id.as_str()),
        ];
        let mut basic = None;
        match (ctx.auth_method, &ctx.client_secret) {
            (AuthMethod::Basic, Some(secret)) => {
                basic = Some((ctx.client_id.as_str(), secret.as_str()))
            }
            (AuthMethod::Post, Some(secret)) => form.push(("client_secret", secret.as_str())),
            _ => {}
        }
        let limit = Some(self.timing().revoke_request);
        match self
            .http()
            .post_form_within(&endpoint, &form, basic, limit)
            .await
        {
            Ok(reply) if reply.is_success() => RevokeOutcome::Revoked,
            // The provider is unwell or busy: it did not answer the question.
            Ok(reply) if reply.status >= 500 || reply.status == 429 => RevokeOutcome::NoAnswer,
            Ok(_) => RevokeOutcome::Refused,
            Err(AuthError::Network(_)) => RevokeOutcome::NoAnswer,
            Err(_) => RevokeOutcome::Refused,
        }
    }
}
