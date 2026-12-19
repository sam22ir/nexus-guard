//! Nexus v1 sign-in flows: the code that puts an account into Nexus and keeps it signed in.
//!
//! - **Browser sign-in** ([`AuthClient::begin_sign_in`], [`BrowserSignIn`]): generic MCP
//!   OAuth for the 24 remote services and for Supabase. Discovery, dynamic client
//!   registration, PKCE (S256), a loopback page, the code exchange.
//! - **Device code** ([`AuthClient::begin_device_sign_in`], [`DeviceSignIn`]): GitHub.
//! - **Finish** ([`finish_sign_in`]): add the account to the [`AccountStore`] and put the
//!   token record in the keychain under `account:<service>:<account_id>`.
//! - **Refresh** ([`AuthClient::refresh`], [`TokenRefresher`]): before a token expires and
//!   once on a 401, wired into `nexus-core`'s gateway.
//! - **Revoke** ([`AuthClient::revoke`]): when an account is removed, ask the provider to
//!   revoke the token (RFC 7009), best effort, one short try.
//!
//! The library never opens a browser: the app opens the URL it is given. It has no
//! logging, and no type that holds a token, code or verifier implements `Debug` or
//! `Display`. Errors say what went wrong in fixed sentences and never repeat a response.
//!
//! This crate is separate from `nexus-core` so that crate stays free of networking.
//!
//! [`AccountStore`]: nexus_core::accounts::AccountStore

mod browser;
mod callback;
mod cancel;
mod client;
mod device;
mod discovery;
mod error;
mod exchange;
mod finish;
mod http;
pub mod policy;
mod refresh;
mod revoke;
mod tokens;

pub use browser::BrowserSignIn;
pub use cancel::CancelHandle;
pub use client::{
    AuthClient, GITHUB_DEVICE_CODE_URL, GITHUB_TOKEN_URL, GithubEndpoints, Overrides, SignInKind,
    SupabaseEndpoints, sign_in_kind,
};
pub use device::{DeviceSignIn, github_client_id};
pub use error::AuthError;
pub use finish::{AccountTarget, SignedIn, finish_sign_in};
pub use http::{RESPONSE_CAP, Timing, fetch_https};
pub use refresh::TokenRefresher;
pub use revoke::RevokeOutcome;
pub use tokens::{AuthMethod, REFRESH_MARGIN_SECS, TokenSet, now_secs};

#[cfg(test)]
mod tests;
