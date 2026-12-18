//! Putting a finished sign-in into the account list and the keychain.

use nexus_core::accounts::{Account, AccountStore};
use nexus_core::catalog::Catalog;
use nexus_core::secrets::{SecretStore, secret_key};

use crate::error::AuthError;
use crate::tokens::TokenSet;

/// A completed sign-in, not yet saved. It holds the tokens, so it has no `Debug`.
pub struct SignedIn {
    service_id: String,
    tokens: TokenSet,
}

impl SignedIn {
    pub(crate) fn new(service_id: String, tokens: TokenSet) -> SignedIn {
        SignedIn { service_id, tokens }
    }

    pub fn service_id(&self) -> &str {
        &self.service_id
    }

    /// When the access token expires (unix seconds), if the provider said.
    pub fn expires_at(&self) -> Option<u64> {
        self.tokens.expires_at()
    }
}

/// Which account a finished sign-in belongs to.
#[derive(Debug, Clone, Copy)]
pub enum AccountTarget<'a> {
    /// A new account with this label (checked with `AccountStore::check_new` before the
    /// sign-in, so the user does not sign in and then hear the name is taken).
    New { label: &'a str },
    /// Sign in again to an account that exists, keeping its id, label and mode. This is
    /// what "Sign in again" does after a call came back `revoked`.
    Existing { label: &'a str },
}

/// Save a finished sign-in. For a new account the order is: add the account (which
/// gives it its id), save the tokens under `account:<service>:<id>`, and if the keychain
/// refuses, take the account out again, so there is never an account without a credential
/// left behind. For an existing account only the credential is replaced.
pub fn finish_sign_in(
    store: &mut AccountStore,
    catalog: &Catalog,
    secrets: &dyn SecretStore,
    signed_in: SignedIn,
    target: AccountTarget<'_>,
) -> Result<Account, AuthError> {
    let secret = signed_in.tokens.to_secret();
    match target {
        AccountTarget::New { label } => {
            let account = store.add(catalog, &signed_in.service_id, label)?;
            if let Err(e) = secrets.set(&secret_key(&account.service, &account.id), &secret) {
                // The account has no credential yet, so removing it deletes nothing real.
                let _ = store.remove(secrets, &account.service, &account.label);
                return Err(AuthError::Store(e.to_string()));
            }
            Ok(account)
        }
        AccountTarget::Existing { label } => {
            let wanted = label.trim().to_lowercase();
            let account = store
                .accounts()
                .iter()
                .find(|a| a.service == signed_in.service_id && a.label.to_lowercase() == wanted)
                .cloned()
                .ok_or_else(|| {
                    AuthError::Store(format!(
                        "There is no {} account called '{}' to sign in to again.",
                        signed_in.service_id,
                        label.trim()
                    ))
                })?;
            secrets
                .set(&secret_key(&account.service, &account.id), &secret)
                .map_err(|e| AuthError::Store(e.to_string()))?;
            Ok(account)
        }
    }
}
