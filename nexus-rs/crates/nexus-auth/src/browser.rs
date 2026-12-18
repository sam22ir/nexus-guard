//! Browser sign-in: begin (discovery, registration, the link to open), wait (the loopback
//! page, with a deadline and cancel), and the token exchange.
//!
//! The library never opens a browser: the app opens [`BrowserSignIn::authorization_url`].

use std::time::Duration;

use nexus_core::catalog::Service;

use crate::cancel::CancelHandle;
use crate::callback::{CallbackListener, CallbackResult};
use crate::client::AuthClient;
use crate::discovery::authorization_url;
use crate::error::AuthError;
use crate::exchange::{pkce_challenge, random_token};
use crate::finish::SignedIn;
use crate::tokens::TokenContext;

/// A sign-in that has begun. It holds the PKCE verifier and the state, so it has no
/// `Debug`.
pub struct BrowserSignIn {
    client: AuthClient,
    service_id: String,
    authorization_url: String,
    redirect_uri: String,
    listener: CallbackListener,
    state: String,
    verifier: String,
    ctx: TokenContext,
    cancel: CancelHandle,
}

impl AuthClient {
    /// Start a browser sign-in: find the service's sign-in, register Nexus, open the
    /// loopback page and build the link. Nothing is waiting until [`BrowserSignIn::wait`].
    pub async fn begin_sign_in(&self, service: &Service) -> Result<BrowserSignIn, AuthError> {
        let discovery = self.discover(service).await?;
        let listener = CallbackListener::bind().await?;
        let redirect_uri = listener.redirect_uri();
        let (client_id, client_secret) = self.register(&discovery, &redirect_uri).await?;
        let state = random_token()?;
        let verifier = random_token()?;
        let url = authorization_url(
            &discovery,
            &client_id,
            &redirect_uri,
            &pkce_challenge(&verifier),
            &state,
        );
        let ctx = self.token_context(&discovery, client_id, client_secret);
        Ok(BrowserSignIn {
            client: self.clone(),
            service_id: service.id.clone(),
            authorization_url: url,
            redirect_uri,
            listener,
            state,
            verifier,
            ctx,
            cancel: CancelHandle::new(),
        })
    }
}

impl BrowserSignIn {
    /// The page for the user to open in their browser.
    pub fn authorization_url(&self) -> &str {
        &self.authorization_url
    }

    pub fn service_id(&self) -> &str {
        &self.service_id
    }

    /// Clone this before [`BrowserSignIn::wait`]; call `cancel()` on it to stop waiting.
    pub fn cancel_handle(&self) -> CancelHandle {
        self.cancel.clone()
    }

    /// Wait for the browser to come back (up to `deadline`), then trade the code for
    /// tokens. The loopback page is closed as soon as the first valid callback arrives.
    /// Nothing is saved: pass the result to [`finish_sign_in`](crate::finish_sign_in).
    pub async fn wait(self, deadline: Duration) -> Result<SignedIn, AuthError> {
        let BrowserSignIn {
            client,
            service_id,
            redirect_uri,
            listener,
            state,
            verifier,
            ctx,
            cancel,
            ..
        } = self;
        let callback = listener
            .wait(&state, deadline, &cancel, client.timing().callback_read)
            .await?;
        let code = match callback {
            CallbackResult::Code(code) => code,
            CallbackResult::ProviderError => return Err(AuthError::Declined),
        };
        let exchange = client.exchange_code(&ctx, &code, &redirect_uri, &verifier);
        let tokens = tokio::select! {
            biased;
            _ = cancel.cancelled() => return Err(AuthError::Cancelled),
            result = exchange => result?,
        };
        Ok(SignedIn::new(service_id, tokens))
    }
}
