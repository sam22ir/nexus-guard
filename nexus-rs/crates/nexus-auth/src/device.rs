//! GitHub sign-in with a device code: Nexus shows a short code, the user approves it on
//! github.com, Nexus polls until it is approved, denied, expired or cancelled.
//!
//! Only the GitHub App's public client id is needed; there is no client secret. The tokens
//! are stored in the same record as every other account's, so they refresh the same way.

use std::time::Duration;

use nexus_core::catalog::{NativeProvider, Service, ServiceKind};
use serde_json::Value;
use tokio::time::{Instant, sleep, sleep_until};

use crate::cancel::CancelHandle;
use crate::client::AuthClient;
use crate::error::AuthError;
use crate::finish::SignedIn;
use crate::tokens::{AuthMethod, TokenContext, now_secs, parse_token_response};

const DEVICE_GRANT: &str = "urn:ietf:params:oauth:grant-type:device_code";
/// `slow_down` adds this many seconds to the interval, for this poll and every later one
/// (RFC 8628, section 3.5).
const SLOW_DOWN_SECS: u32 = 5;
/// Give up after this many polls in a row that could not reach GitHub or got no usable answer.
const MAX_FAILED_POLLS: u32 = 3;

/// The public client id of the Nexus GitHub App. A runtime `NEXUS_GITHUB_CLIENT_ID` wins
/// over one baked in at build time. `None` means this build is not set up for GitHub.
pub fn github_client_id() -> Option<String> {
    std::env::var("NEXUS_GITHUB_CLIENT_ID")
        .ok()
        .or_else(|| option_env!("NEXUS_GITHUB_CLIENT_ID").map(str::to_string))
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// A device sign-in that has begun. It holds the device code, so it has no `Debug`.
pub struct DeviceSignIn {
    client: AuthClient,
    service_id: String,
    client_id: String,
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: u64,
    cancel: CancelHandle,
}

enum Poll {
    Pending,
    SlowDown(Option<u64>),
    Expired,
    Denied,
    Done(crate::tokens::TokenSet),
}

fn short_text(value: Option<&Value>, max: usize) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty() && s.len() <= max && !s.chars().any(char::is_control))
        .map(str::to_string)
}

impl AuthClient {
    /// Ask GitHub for a device code. Show [`DeviceSignIn::user_code`] and open
    /// [`DeviceSignIn::verification_uri`], then call [`DeviceSignIn::wait`].
    pub async fn begin_device_sign_in(
        &self,
        service: &Service,
        client_id: &str,
    ) -> Result<DeviceSignIn, AuthError> {
        if service.kind != ServiceKind::Native(NativeProvider::Github) {
            return Err(AuthError::NotSupported(format!(
                "{} does not sign in with a device code.",
                service.name
            )));
        }
        let client_id = client_id.trim();
        if client_id.is_empty() || client_id.len() > 256 || client_id.chars().any(char::is_control)
        {
            return Err(AuthError::NotSupported(
                "This build of Nexus is not set up for GitHub (no GitHub App client id)."
                    .to_string(),
            ));
        }
        let url = self
            .policy()
            .check("GitHub address", &self.inner.github.device_code_url)?;
        let reply = self
            .http()
            .post_form(&url, &[("client_id", client_id)], None)
            .await?;
        let unusable = || {
            AuthError::Provider(
                "GitHub did not start the sign-in. Check that device flow is turned on for the Nexus GitHub App."
                    .to_string(),
            )
        };
        let value = reply.json().ok_or_else(unusable)?;
        let (Some(device_code), Some(user_code), Some(uri)) = (
            short_text(value.get("device_code"), 1024),
            short_text(value.get("user_code"), 64),
            short_text(value.get("verification_uri"), 2048),
        ) else {
            return Err(unusable());
        };
        let verification = self.policy().check("GitHub verification address", &uri)?;
        self.policy()
            .check_same_host("GitHub verification address", &verification, &url)?;
        Ok(DeviceSignIn {
            client: self.clone(),
            service_id: service.id.clone(),
            client_id: client_id.to_string(),
            device_code,
            user_code,
            verification_uri: verification.to_string(),
            expires_in: value
                .get("expires_in")
                .and_then(Value::as_u64)
                .unwrap_or(900)
                .clamp(1, 3600),
            interval: value
                .get("interval")
                .and_then(Value::as_u64)
                .unwrap_or(5)
                .clamp(1, 600),
            cancel: CancelHandle::new(),
        })
    }

    async fn poll_device(&self, sign_in: &DeviceSignIn) -> Result<Poll, AuthError> {
        let url = self
            .policy()
            .check("GitHub address", &self.inner.github.token_url)?;
        let reply = self
            .http()
            .post_form(
                &url,
                &[
                    ("client_id", sign_in.client_id.as_str()),
                    ("device_code", sign_in.device_code.as_str()),
                    ("grant_type", DEVICE_GRANT),
                ],
                None,
            )
            .await?;
        let Some(value) = reply.json() else {
            return Err(AuthError::Provider(
                "GitHub returned something unexpected. Try again in a moment.".to_string(),
            ));
        };
        if let Some(code) = value.get("error").and_then(Value::as_str) {
            return match code {
                "authorization_pending" => Ok(Poll::Pending),
                "slow_down" => Ok(Poll::SlowDown(value.get("interval").and_then(Value::as_u64))),
                "expired_token" => Ok(Poll::Expired),
                "access_denied" => Ok(Poll::Denied),
                "incorrect_client_credentials" | "unauthorized_client" | "device_flow_disabled" => {
                    Err(AuthError::NotSupported(
                        "The Nexus GitHub App is not set up correctly. Check its client ID and that device flow is on."
                            .to_string(),
                    ))
                }
                _ => Err(AuthError::Provider(
                    "GitHub did not complete the sign-in. Try connecting again.".to_string(),
                )),
            };
        }
        let ctx = TokenContext {
            token_endpoint: url.to_string(),
            // A public device-flow client has no secret, and GitHub's revoke calls need one.
            revocation_endpoint: None,
            client_id: sign_in.client_id.clone(),
            client_secret: None,
            auth_method: AuthMethod::None,
            resource: None,
            scope: None,
            previous_refresh_token: None,
        };
        match parse_token_response(reply.status, &reply.body, now_secs(), &ctx) {
            Ok(tokens) => Ok(Poll::Done(tokens)),
            Err(_) => Err(AuthError::Provider(
                "GitHub did not complete the sign-in. Try connecting again.".to_string(),
            )),
        }
    }
}

impl DeviceSignIn {
    /// The short code the user types in at GitHub. Not secret: it is meant to be shown.
    pub fn user_code(&self) -> &str {
        &self.user_code
    }

    /// Where the user types the code.
    pub fn verification_uri(&self) -> &str {
        &self.verification_uri
    }

    /// How long the code is good for, in seconds.
    pub fn expires_in_secs(&self) -> u64 {
        self.expires_in
    }

    pub fn service_id(&self) -> &str {
        &self.service_id
    }

    /// Clone this before [`DeviceSignIn::wait`]; call `cancel()` on it to stop waiting.
    pub fn cancel_handle(&self) -> CancelHandle {
        self.cancel.clone()
    }

    /// Poll until the user approves. Waits `interval` between polls and adds five seconds
    /// to it for good on each `slow_down`; stops when the code expires, the user denies it,
    /// the sign-in is cancelled, or GitHub cannot be reached three polls in a row.
    pub async fn wait(self) -> Result<SignedIn, AuthError> {
        let unit = self.client.timing().second;
        let end = Instant::now() + unit.saturating_mul(self.expires_in as u32);
        let mut interval: Duration = unit.saturating_mul(self.interval as u32);
        let mut failed_polls = 0;
        loop {
            tokio::select! {
                biased;
                _ = self.cancel.cancelled() => return Err(AuthError::Cancelled),
                _ = sleep_until(end) => return Err(AuthError::Expired),
                _ = sleep(interval) => {}
            }
            let poll = self.client.poll_device(&self);
            let result = tokio::select! {
                biased;
                _ = self.cancel.cancelled() => return Err(AuthError::Cancelled),
                _ = sleep_until(end) => return Err(AuthError::Expired),
                result = poll => result,
            };
            match result {
                Ok(Poll::Pending) => failed_polls = 0,
                Ok(Poll::SlowDown(server)) => {
                    failed_polls = 0;
                    interval = interval.saturating_add(unit.saturating_mul(SLOW_DOWN_SECS));
                    if let Some(seconds) = server {
                        interval = interval.max(unit.saturating_mul(seconds.min(600) as u32));
                    }
                }
                Ok(Poll::Expired) => return Err(AuthError::Expired),
                Ok(Poll::Denied) => return Err(AuthError::Declined),
                Ok(Poll::Done(tokens)) => return Ok(SignedIn::new(self.service_id, tokens)),
                Err(e @ AuthError::NotSupported(_)) => return Err(e),
                Err(e) => {
                    failed_polls += 1;
                    if failed_polls >= MAX_FAILED_POLLS {
                        return Err(e);
                    }
                }
            }
        }
    }
}
