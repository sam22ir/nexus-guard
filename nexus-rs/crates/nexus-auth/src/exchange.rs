//! Token endpoint requests: trading a code for tokens, and a refresh token for new ones.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sha2::{Digest, Sha256};

use crate::client::AuthClient;
use crate::error::AuthError;
use crate::tokens::{
    AuthMethod, TokenContext, TokenFailure, TokenSet, now_secs, parse_token_response,
};

/// 32 random bytes as 43 URL-safe characters: a PKCE verifier, or an OAuth `state`.
pub(crate) fn random_token() -> Result<String, AuthError> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|_| {
        AuthError::Store("The system random source failed, so Nexus did not sign in.".to_string())
    })?;
    Ok(URL_SAFE_NO_PAD.encode(bytes))
}

/// The PKCE `S256` challenge for a verifier (RFC 7636).
pub(crate) fn pkce_challenge(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

impl AuthClient {
    /// One request to `ctx.token_endpoint`. The address is checked again here, so a
    /// refresh token is never sent anywhere the policy would not have allowed at sign-in.
    pub(crate) async fn token_request(
        &self,
        ctx: &TokenContext,
        mut form: Vec<(&'static str, String)>,
    ) -> Result<TokenSet, TokenFailure> {
        let endpoint = self
            .policy()
            .check("token address", &ctx.token_endpoint)
            .map_err(TokenFailure::Other)?;
        form.push(("client_id", ctx.client_id.clone()));
        let mut basic = None;
        match (ctx.auth_method, &ctx.client_secret) {
            (AuthMethod::Basic, Some(secret)) => {
                basic = Some((ctx.client_id.as_str(), secret.as_str()))
            }
            (AuthMethod::Post, Some(secret)) => form.push(("client_secret", secret.clone())),
            _ => {}
        }
        let fields: Vec<(&str, &str)> = form.iter().map(|(k, v)| (*k, v.as_str())).collect();
        let reply = self
            .http()
            .post_form(&endpoint, &fields, basic)
            .await
            .map_err(TokenFailure::Other)?;
        parse_token_response(reply.status, &reply.body, now_secs(), ctx)
    }

    /// Trade an authorization code for tokens. The code is single use.
    pub(crate) async fn exchange_code(
        &self,
        ctx: &TokenContext,
        code: &str,
        redirect_uri: &str,
        verifier: &str,
    ) -> Result<TokenSet, AuthError> {
        let mut form = vec![
            ("grant_type", "authorization_code".to_string()),
            ("code", code.to_string()),
            ("redirect_uri", redirect_uri.to_string()),
            ("code_verifier", verifier.to_string()),
        ];
        if let Some(resource) = &ctx.resource {
            form.push(("resource", resource.clone()));
        }
        self.token_request(ctx, form)
            .await
            .map_err(|failure| match failure {
                TokenFailure::Rejected => AuthError::Provider(
                    "The service did not complete the sign-in. Try connecting again.".to_string(),
                ),
                TokenFailure::Other(e) => e,
            })
    }
}
