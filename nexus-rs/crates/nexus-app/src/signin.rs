//! The sign-in step behind small traits, so the panel's logic runs against a pretend
//! provider in tests and against `nexus-auth` for real.
//!
//! Handles that hold a token, code or verifier (`BrowserSignIn`, `DeviceSignIn`,
//! `SignedIn`) never leave this module and the backend: messages carry only the attempt
//! number and what the user needs to see.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use nexus_auth::{
    AccountTarget, AuthClient, AuthError, BrowserSignIn, CancelHandle, DeviceSignIn, RevokeOutcome,
    SignInKind, SignedIn, TokenSet, finish_sign_in, sign_in_kind,
};
use nexus_core::accounts::{Account, AccountStore};
use nexus_core::catalog::{Catalog, Service};
use nexus_core::secrets::{Secret, SecretStore};

use crate::hidden::Hidden;
use crate::model::AttemptInfo;

pub type Fut<T> = Pin<Box<dyn Future<Output = T> + Send>>;

/// A sign-in that finished at the provider and is not saved yet.
pub trait Completed: Send {
    fn save(
        self: Box<Self>,
        store: &mut AccountStore,
        catalog: &Catalog,
        secrets: &dyn SecretStore,
        target: AccountTarget<'_>,
    ) -> Result<Account, AuthError>;
}

/// A sign-in that has started: its link or code is ready and it can be waited on.
pub trait Attempt: Send {
    fn info(&self) -> AttemptInfo;
    fn cancel_handle(&self) -> CancelHandle;
    fn wait(self: Box<Self>, deadline: Duration) -> Fut<Result<Box<dyn Completed>, AuthError>>;
}

pub trait SignInDriver: Send + Sync {
    fn begin(&self, service: Service) -> Fut<Result<Box<dyn Attempt>, AuthError>>;
    /// Ask the provider to revoke a saved sign-in (the keychain's record, already deleted
    /// here). Best effort and never an error: see [`RevokeOutcome`]. The record goes in and
    /// only the plain outcome comes out.
    fn revoke(&self, service: Service, record: Secret) -> Fut<RevokeOutcome>;
}

/// `nexus-auth`, for real: production endpoints only.
pub struct RealSignIn {
    client: AuthClient,
    github_client_id: Option<String>,
}

impl RealSignIn {
    pub fn new(github_client_id: Option<String>) -> Result<RealSignIn, AuthError> {
        Ok(RealSignIn {
            client: AuthClient::new()?,
            github_client_id,
        })
    }
}

impl SignInDriver for RealSignIn {
    fn begin(&self, service: Service) -> Fut<Result<Box<dyn Attempt>, AuthError>> {
        let client = self.client.clone();
        let github_client_id = self.github_client_id.clone();
        Box::pin(async move {
            match sign_in_kind(&service) {
                Some(SignInKind::Browser) => {
                    let inner = client.begin_sign_in(&service).await?;
                    Ok(Box::new(BrowserAttempt(inner)) as Box<dyn Attempt>)
                }
                Some(SignInKind::DeviceCode) => {
                    let client_id = github_client_id.unwrap_or_default();
                    let inner = client.begin_device_sign_in(&service, &client_id).await?;
                    Ok(Box::new(DeviceAttempt(inner)) as Box<dyn Attempt>)
                }
                None => Err(AuthError::NotSupported(format!(
                    "{} has no sign-in address, so Nexus never contacts it.",
                    service.name
                ))),
            }
        })
    }

    fn revoke(&self, service: Service, record: Secret) -> Fut<RevokeOutcome> {
        RealSignIn::revoke_with(self.client.clone(), service, record)
    }
}

impl RealSignIn {
    fn revoke_with(client: AuthClient, service: Service, record: Secret) -> Fut<RevokeOutcome> {
        Box::pin(async move {
            match TokenSet::from_secret(&record) {
                Some(tokens) => client.revoke(&service, &tokens).await,
                // Not a record Nexus wrote: there is nothing it can send.
                None => RevokeOutcome::Refused,
            }
        })
    }
}

struct BrowserAttempt(BrowserSignIn);
struct DeviceAttempt(DeviceSignIn);
struct RealCompleted(SignedIn);

impl Attempt for BrowserAttempt {
    fn info(&self) -> AttemptInfo {
        AttemptInfo::Browser {
            url: Hidden::new(self.0.authorization_url()),
        }
    }

    fn cancel_handle(&self) -> CancelHandle {
        self.0.cancel_handle()
    }

    fn wait(self: Box<Self>, deadline: Duration) -> Fut<Result<Box<dyn Completed>, AuthError>> {
        Box::pin(async move {
            let signed_in = self.0.wait(deadline).await?;
            Ok(Box::new(RealCompleted(signed_in)) as Box<dyn Completed>)
        })
    }
}

impl Attempt for DeviceAttempt {
    fn info(&self) -> AttemptInfo {
        AttemptInfo::Device {
            user_code: Hidden::new(self.0.user_code()),
            verification_uri: self.0.verification_uri().to_string(),
            expires_in_secs: self.0.expires_in_secs(),
        }
    }

    fn cancel_handle(&self) -> CancelHandle {
        self.0.cancel_handle()
    }

    // The device code's own lifetime ends the wait, so `deadline` is not needed here.
    fn wait(self: Box<Self>, _deadline: Duration) -> Fut<Result<Box<dyn Completed>, AuthError>> {
        Box::pin(async move {
            let signed_in = self.0.wait().await?;
            Ok(Box::new(RealCompleted(signed_in)) as Box<dyn Completed>)
        })
    }
}

impl Completed for RealCompleted {
    fn save(
        self: Box<Self>,
        store: &mut AccountStore,
        catalog: &Catalog,
        secrets: &dyn SecretStore,
        target: AccountTarget<'_>,
    ) -> Result<Account, AuthError> {
        finish_sign_in(store, catalog, secrets, self.0, target)
    }
}
