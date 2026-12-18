//! One error type for every sign-in step. Its text is written for the user and never
//! contains a token, a code, a verifier or a response body: only fixed sentences, the
//! service's name and, for a refused address, the host that was refused.

use std::fmt;

use nexus_core::accounts::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthError {
    /// The user (or the app) stopped waiting. Nothing was saved.
    Cancelled,
    /// The browser did not come back before the deadline.
    TimedOut,
    /// The device code ran out before it was approved.
    Expired,
    /// The user said no at the provider.
    Declined,
    /// This service cannot be signed in to this way.
    NotSupported(String),
    /// An address or an answer Nexus will not use: not https, a foreign host, a redirect,
    /// a resource that is not this service. Nothing secret was sent.
    Refused(String),
    /// A response was bigger than Nexus reads.
    TooLarge(String),
    /// The service could not be reached, or did not answer in time.
    Network(String),
    /// The service answered, but not with a sign-in Nexus can use.
    Provider(String),
    /// The provider refused the refresh token (or the client): sign in again.
    Rejected,
    /// The account list or the keychain.
    Store(String),
}

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AuthError::Cancelled => f.write_str("The sign-in was cancelled."),
            AuthError::TimedOut => f.write_str("The sign-in took too long. Start again."),
            AuthError::Expired => {
                f.write_str("The code ran out before it was approved. Start again.")
            }
            AuthError::Declined => {
                f.write_str("The sign-in was declined or did not complete. Try connecting again.")
            }
            AuthError::Rejected => {
                f.write_str("The service no longer accepts this sign-in. Sign in again.")
            }
            AuthError::NotSupported(m)
            | AuthError::Refused(m)
            | AuthError::TooLarge(m)
            | AuthError::Network(m)
            | AuthError::Provider(m)
            | AuthError::Store(m) => f.write_str(m),
        }
    }
}

impl std::error::Error for AuthError {}

impl From<StoreError> for AuthError {
    fn from(e: StoreError) -> Self {
        AuthError::Store(e.to_string())
    }
}
