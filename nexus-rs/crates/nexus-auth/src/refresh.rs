//! Renewing a sign-in: [`AuthClient::refresh`] for one record, and [`TokenRefresher`],
//! which plugs it into `nexus-core`'s gateway so it happens before a token expires and
//! once when a service answers 401.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use nexus_core::catalog::{NativeProvider, Service, ServiceKind};
use nexus_core::gateway::{CredentialRefresher, RefreshOutcome, RefreshReason, RefreshRequest};
use nexus_core::secrets::Secret;
use tokio::runtime::Handle;

use crate::client::AuthClient;
use crate::error::AuthError;
use crate::tokens::{TokenFailure, TokenSet, now_secs};

impl AuthClient {
    /// Trade the refresh token for new tokens, keeping the same client. A provider that
    /// refuses the grant is [`AuthError::Rejected`] (sign in again); a network or server
    /// failure is some other error and the sign-in may still be good.
    pub async fn refresh(
        &self,
        service: &Service,
        tokens: &TokenSet,
    ) -> Result<TokenSet, AuthError> {
        let refresh_token = tokens.refresh_token().ok_or_else(|| {
            AuthError::NotSupported(
                "This sign-in cannot be renewed. Connect the service again.".to_string(),
            )
        })?;
        self.check_stored_token_endpoint(service, tokens.token_endpoint())?;
        let ctx = tokens.context();
        let mut form = vec![
            ("grant_type", "refresh_token".to_string()),
            ("refresh_token", refresh_token.to_string()),
        ];
        if let Some(resource) = &ctx.resource {
            form.push(("resource", resource.clone()));
        }
        self.token_request(&ctx, form)
            .await
            .map_err(|failure| match failure {
                TokenFailure::Rejected => AuthError::Rejected,
                TokenFailure::Other(e) => e,
            })
    }

    /// The address a stored record will send its refresh token to must still be one Nexus
    /// would have signed in with: GitHub's and Supabase's are fixed; any other must pass the
    /// address policy.
    fn check_stored_token_endpoint(
        &self,
        service: &Service,
        endpoint: &str,
    ) -> Result<(), AuthError> {
        let fixed = match &service.kind {
            ServiceKind::Native(NativeProvider::Github) => Some(&self.inner.github.token_url),
            ServiceKind::Native(NativeProvider::Supabase) => Some(&self.inner.supabase.token),
            _ => None,
        };
        match fixed {
            Some(expected) if expected == endpoint => Ok(()),
            Some(_) => Err(AuthError::Refused(format!(
                "The saved {} sign-in points at an address Nexus does not use, so it was not renewed. Sign in again.",
                service.name
            ))),
            None => self.policy().check("token address", endpoint).map(|_| ()),
        }
    }
}

/// The gateway's refresher. The gateway runs on a blocking thread (the server calls it
/// from `spawn_blocking`), where `Handle::block_on` is allowed, as in `nexus-mcp`'s
/// upstream client; do not call it from a thread that is running async tasks.
pub struct TokenRefresher {
    client: AuthClient,
    handle: Handle,
    locks: Mutex<HashMap<String, Arc<Mutex<()>>>>,
}

impl TokenRefresher {
    pub fn new(handle: Handle) -> Result<TokenRefresher, AuthError> {
        Ok(Self::with_client(handle, AuthClient::new()?))
    }

    pub fn with_client(handle: Handle, client: AuthClient) -> TokenRefresher {
        TokenRefresher {
            client,
            handle,
            locks: Mutex::new(HashMap::new()),
        }
    }

    fn lock_for(&self, key: &str) -> Arc<Mutex<()>> {
        let mut locks = self.locks.lock().unwrap_or_else(|p| p.into_inner());
        locks.entry(key.to_string()).or_default().clone()
    }
}

impl CredentialRefresher for TokenRefresher {
    fn refresh(&self, request: &RefreshRequest<'_>) -> RefreshOutcome {
        // Not a token record (a bare key), or nothing to renew it with: nothing to do.
        let Some(current) = TokenSet::from_secret(request.current) else {
            return RefreshOutcome::Unchanged;
        };
        if !current.can_refresh() {
            return RefreshOutcome::Unchanged;
        }
        if request.reason == RefreshReason::Due && !current.needs_refresh(now_secs()) {
            return RefreshOutcome::Unchanged;
        }

        // One refresh per account at a time. Inside the lock, read the keychain again: if
        // the credential is no longer the one the caller holds, another call already renewed
        // it, and a rotating provider would refuse the refresh token a second time.
        let lock = self.lock_for(request.key);
        let _guard = lock.lock().unwrap_or_else(|p| p.into_inner());
        match request.secrets.get(request.key) {
            Ok(Some(stored)) if stored.expose() != request.current.expose() => {
                return RefreshOutcome::Renewed(stored);
            }
            Err(e) => return RefreshOutcome::Failed(e.to_string()),
            _ => {}
        }

        match self
            .handle
            .block_on(self.client.refresh(request.service, &current))
        {
            Ok(renewed) => {
                let secret: Secret = renewed.to_secret();
                match request.secrets.set(request.key, &secret) {
                    Ok(()) => RefreshOutcome::Renewed(secret),
                    // The old refresh token may now be dead, and the new one could not be
                    // saved: do not pretend this worked.
                    Err(e) => RefreshOutcome::Failed(e.to_string()),
                }
            }
            Err(AuthError::Rejected) => RefreshOutcome::Revoked,
            Err(e) => RefreshOutcome::Failed(e.to_string()),
        }
    }
}
