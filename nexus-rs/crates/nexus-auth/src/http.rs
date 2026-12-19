//! The one HTTP client every sign-in request goes through.
//!
//! Redirects are off (a redirect would carry a code or a refresh token to an address Nexus
//! never checked, and a 307 re-sends the body), every request has a timeout, and a response
//! is read in chunks and refused once it passes the cap. Errors carry fixed sentences:
//! never the `reqwest` error text, which can include the address, and never a response body.

use std::sync::Once;
use std::time::Duration;

use reqwest::redirect::Policy;
use serde_json::Value;
use url::Url;

use crate::error::AuthError;

/// The most a metadata, registration or token response may be.
pub const RESPONSE_CAP: usize = 1024 * 1024;

/// Time limits. The provider's own numbers (a device code's `interval` and `expires_in`)
/// are in seconds; [`Timing::second`] is how long Nexus takes one to be, so tests can run
/// a device flow in milliseconds.
#[derive(Debug, Clone)]
pub struct Timing {
    pub connect: Duration,
    /// For the whole request, including reading the body.
    pub request: Duration,
    pub second: Duration,
    /// How long a connection to the loopback page may take to send its request.
    pub callback_read: Duration,
    /// How long asking a provider to revoke a token may take, from connecting to the last
    /// byte. Short: removing an account must never wait on a provider that is down.
    pub revoke_request: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Timing {
            connect: Duration::from_secs(10),
            request: Duration::from_secs(20),
            second: Duration::from_secs(1),
            callback_read: Duration::from_secs(3),
            revoke_request: Duration::from_secs(5),
        }
    }
}

fn install_crypto_provider() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // Another provider already installed in this process is fine. `ring` is used rather
        // than aws-lc-rs so no build needs NASM or CMake on Windows.
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// A response, read and capped. Nothing here is logged or printed.
pub(crate) struct Reply {
    pub status: u16,
    pub www_authenticate: Option<String>,
    pub body: Vec<u8>,
}

impl Reply {
    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }

    pub fn json(&self) -> Option<Value> {
        serde_json::from_slice(&self.body).ok()
    }
}

#[derive(Clone)]
pub(crate) struct Http {
    client: reqwest::Client,
}

impl Http {
    pub fn new(timing: &Timing, https_only: bool) -> Result<Http, AuthError> {
        install_crypto_provider();
        let client = reqwest::Client::builder()
            .redirect(Policy::none())
            .https_only(https_only)
            .connect_timeout(timing.connect)
            .timeout(timing.request)
            .user_agent(format!("nexus-guard/{}", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(|_| {
                AuthError::Network("Nexus could not set up its network client.".to_string())
            })?;
        Ok(Http { client })
    }

    pub async fn get(&self, url: &Url) -> Result<Reply, AuthError> {
        finish(
            self.client
                .get(url.clone())
                .header("Accept", "application/json"),
        )
        .await
    }

    /// An unauthenticated JSON-RPC `initialize`, to make the service say where its sign-in
    /// metadata is. Any answer is fine; only the challenge header matters.
    pub async fn probe(&self, url: &Url) -> Result<Reply, AuthError> {
        const INIT: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"nexus-guard","version":"1"}}}"#;
        finish(
            self.client
                .post(url.clone())
                .header("Accept", "application/json, text/event-stream")
                .header("Content-Type", "application/json")
                .body(INIT),
        )
        .await
    }

    pub async fn post_json(&self, url: &Url, body: &Value) -> Result<Reply, AuthError> {
        finish(
            self.client
                .post(url.clone())
                .header("Accept", "application/json")
                .header("Content-Type", "application/json")
                .body(body.to_string()),
        )
        .await
    }

    /// A form post. `basic` is a client id and secret for `client_secret_basic`.
    pub async fn post_form(
        &self,
        url: &Url,
        fields: &[(&str, &str)],
        basic: Option<(&str, &str)>,
    ) -> Result<Reply, AuthError> {
        self.post_form_within(url, fields, basic, None).await
    }

    /// [`Http::post_form`] with its own time limit, shorter than the client's.
    pub async fn post_form_within(
        &self,
        url: &Url,
        fields: &[(&str, &str)],
        basic: Option<(&str, &str)>,
        limit: Option<Duration>,
    ) -> Result<Reply, AuthError> {
        let body = url::form_urlencoded::Serializer::new(String::new())
            .extend_pairs(fields.iter().copied())
            .finish();
        let mut request = self
            .client
            .post(url.clone())
            .header("Accept", "application/json")
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(body);
        if let Some((id, secret)) = basic {
            request = request.basic_auth(id, Some(secret));
        }
        if let Some(limit) = limit {
            request = request.timeout(limit);
        }
        finish(request).await
    }
}

/// Fetch one small public file over https: the update manifest and its signature. The same
/// rules as every sign-in request (https only, no redirects, a timeout, a size cap), and
/// nothing about the user goes with it.
pub async fn fetch_https(url: &str) -> Result<Vec<u8>, AuthError> {
    let url = Url::parse(url)
        .map_err(|_| AuthError::Refused("That address is not valid.".to_string()))?;
    if url.scheme() != "https" {
        return Err(AuthError::Refused(
            "Nexus only fetches update information over https.".to_string(),
        ));
    }
    let reply = Http::new(&Timing::default(), true)?.get(&url).await?;
    if !reply.is_success() {
        return Err(AuthError::Network(
            "The update server did not give the information. Try again later.".to_string(),
        ));
    }
    Ok(reply.body)
}

async fn finish(request: reqwest::RequestBuilder) -> Result<Reply, AuthError> {
    let mut response = request.send().await.map_err(network_error)?;
    let status = response.status();
    if status.is_redirection() {
        return Err(AuthError::Refused(
            "The service tried to send Nexus to another address, so Nexus stopped. Nothing was sent on."
                .to_string(),
        ));
    }
    let too_large = || {
        AuthError::TooLarge(
            "The service sent more data than Nexus reads, so it stopped.".to_string(),
        )
    };
    if response
        .content_length()
        .is_some_and(|n| n > RESPONSE_CAP as u64)
    {
        return Err(too_large());
    }
    let www_authenticate = response
        .headers()
        .get(reqwest::header::WWW_AUTHENTICATE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(network_error)? {
        if body.len() + chunk.len() > RESPONSE_CAP {
            return Err(too_large());
        }
        body.extend_from_slice(&chunk);
    }
    Ok(Reply {
        status: status.as_u16(),
        www_authenticate,
        body,
    })
}

fn network_error(error: reqwest::Error) -> AuthError {
    if error.is_timeout() {
        AuthError::Network("The service did not answer in time. Try again in a moment.".to_string())
    } else {
        AuthError::Network(
            "Could not reach the service. Check your network, then try again.".to_string(),
        )
    }
}
