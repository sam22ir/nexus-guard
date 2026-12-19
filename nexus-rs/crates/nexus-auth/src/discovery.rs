//! Finding where a service's sign-in is, registering Nexus there, and building the link
//! the user opens.
//!
//! Every address a service names goes through [`EndpointPolicy`](crate::policy) before it
//! is contacted: https, public host, and the authorization, token and registration
//! endpoints on the issuer's own host. The `resource` a service advertises must be that
//! service. Nothing here keeps a response body, and no error repeats one.

use nexus_core::catalog::{NativeProvider, Service, ServiceKind};
use serde_json::{Value, json};
use url::Url;

use crate::client::AuthClient;
use crate::error::AuthError;
use crate::policy::{extract_resource_metadata, origin_of, resource_matches, resource_url};
use crate::tokens::{AuthMethod, TokenContext};

/// What discovery found: where to send the user, where to trade the code, how to
/// register, and which scopes to ask for.
#[derive(Debug, Clone)]
pub(crate) struct Discovery {
    pub resource: String,
    pub authorization_endpoint: Url,
    pub token_endpoint: Url,
    pub registration_endpoint: Url,
    /// RFC 7009, when the server advertises one that passes the same checks as the others.
    /// An advertised address that fails them is dropped, not an error: signing in does not
    /// need it, so it only means "revoking is not offered".
    pub revocation_endpoint: Option<Url>,
    /// Space-separated; empty means ask for none.
    pub scope: String,
    pub auth_method: AuthMethod,
}

/// A URL as a resource identifier: no trailing `/` on a bare origin.
fn resource_string(url: &Url) -> String {
    let text = url.as_str();
    if url.path() == "/" {
        text.trim_end_matches('/').to_string()
    } else {
        text.to_string()
    }
}

/// Words that say a scope can change, move, grant or spend something. A scope that holds
/// one of them anywhere, as a whole word between separators (`-`, `_`, `:`, `.`, `/` or a
/// space), is never requested, whatever else it says: `issues:read_update` starts with
/// "read" and still writes. Plurals are listed because only whole words match.
///
/// This list can never be complete: scope names are the provider's own, so it is a best
/// effort that keeps the obvious write-like names out of the request. It is not the
/// security boundary (that is the gateway's annotation rule and the keychain); the consent
/// screen the provider shows is the check that counts.
const WRITE_WORDS: &[&str] = &[
    "write",
    "writes",
    "admin",
    "delete",
    "deletes",
    "manage",
    "all",
    "full",
    "access",
    "update",
    "updates",
    "create",
    "creates",
    "edit",
    "edits",
    "modify",
    "send",
    "post",
    "put",
    "patch",
    "execute",
    "push",
    "publish",
    "upload",
    "insert",
    "remove",
    "change",
    "owner",
    "root",
    "grant",
    "revoke",
    "invite",
    "deploy",
    "import",
    // Money and approval.
    "merge",
    "merges",
    "approve",
    "approves",
    "approval",
    "approvals",
    "transfer",
    "transfers",
    "pay",
    "pays",
    "payment",
    "payments",
    "billing",
    "charge",
    "charges",
    "refund",
    "refunds",
    // Verbs that end, cancel or hand back something.
    "cancel",
    "close",
    "trigger",
    "commit",
    "destroy",
    "drop",
    "purge",
    "wipe",
    "withdraw",
    // Acting as someone, or with more rights than the user's own.
    "sign",
    "signs",
    "impersonate",
    "impersonation",
    "sudo",
    "superuser",
    "elevated",
    "privileged",
];

/// Scopes whose names say read or view, minus any that also name a write-like word or are a
/// wildcard. Asked for at sign-in so the provider itself keeps the token read-only wherever
/// it lets us. Empty means "no read-only scope advertised"; the caller then asks for
/// nothing and relies on Nexus's own read-only rule for tools.
///
/// Best effort, not the boundary: the names are the provider's, and one that says "read"
/// can still do more than that. See [`WRITE_WORDS`].
pub(crate) fn read_scopes(supported: &[String]) -> Vec<String> {
    let is_word = |s: &str, word: &str| {
        s.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|part| part.eq_ignore_ascii_case(word))
    };
    let mut picked: Vec<String> = supported
        .iter()
        .filter(|scope| {
            let reads =
                is_word(scope, "read") || is_word(scope, "viewer") || is_word(scope, "view");
            // A pattern such as `read:*` stands for scopes nobody has looked at.
            let wildcard = scope.contains(['*', '?']);
            let writes = WRITE_WORDS.iter().any(|bad| is_word(scope, bad));
            reads && !wildcard && !writes
        })
        .cloned()
        .collect();
    // Keep the sign-in renewable.
    if supported.iter().any(|s| s == "offline_access") && !picked.is_empty() {
        picked.push("offline_access".to_string());
    }
    picked
}

fn strings(value: Option<&Value>) -> Vec<String> {
    value
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn auth_method_from(methods: &[String]) -> Result<AuthMethod, AuthError> {
    if methods.is_empty() || methods.iter().any(|m| m == "none") {
        Ok(AuthMethod::None)
    } else if methods.iter().any(|m| m == "client_secret_post") {
        Ok(AuthMethod::Post)
    } else if methods.iter().any(|m| m == "client_secret_basic") {
        Ok(AuthMethod::Basic)
    } else {
        Err(AuthError::NotSupported(
            "This service needs a sign-in method Nexus does not support yet.".to_string(),
        ))
    }
}

impl AuthClient {
    pub(crate) async fn discover(&self, service: &Service) -> Result<Discovery, AuthError> {
        let upstream = service.upstream_url().ok_or_else(|| {
            AuthError::NotSupported(format!(
                "{} has no address Nexus can sign in to.",
                service.name
            ))
        })?;
        let service_url = resource_url(upstream)?;
        self.policy()
            .check("service address", service_url.as_str())?;
        match &service.kind {
            ServiceKind::Native(NativeProvider::Supabase) => self.supabase_discovery(&service_url),
            ServiceKind::Native(NativeProvider::Github) => Err(AuthError::NotSupported(
                "GitHub signs in with a code, not a browser page.".to_string(),
            )),
            ServiceKind::NoAddress => Err(AuthError::NotSupported(format!(
                "{} has no address Nexus can sign in to.",
                service.name
            ))),
            ServiceKind::Remote { .. } => self.discover_generic(&service_url).await,
        }
    }

    fn supabase_discovery(&self, service_url: &Url) -> Result<Discovery, AuthError> {
        let fixed = &self.inner.supabase;
        let authorization = self
            .policy()
            .check("sign-in address", &fixed.authorization)?;
        let token = self.policy().check("token address", &fixed.token)?;
        let registration = self
            .policy()
            .check("registration address", &fixed.registration)?;
        self.policy()
            .check_same_host("token address", &token, &authorization)?;
        self.policy()
            .check_same_host("registration address", &registration, &authorization)?;
        if !resource_matches(service_url, &fixed.resource) {
            return Err(AuthError::Refused(
                "Supabase's sign-in is for a different address than its MCP server, so Nexus stopped."
                    .to_string(),
            ));
        }
        Ok(Discovery {
            resource: fixed.resource.clone(),
            authorization_endpoint: authorization,
            token_endpoint: token,
            registration_endpoint: registration,
            // Checked 2026-12-19: api.supabase.com's authorization-server metadata does not
            // advertise a revocation endpoint, so Supabase has none here either.
            revocation_endpoint: None,
            scope: fixed.scope.clone(),
            auth_method: AuthMethod::None,
        })
    }

    /// The first of `candidates` that answers with a JSON object that passes `accept`,
    /// and, when none does, the first error worth reporting (a redirect, an oversize body).
    async fn first_json(
        &self,
        candidates: &[Url],
        accept: impl Fn(&Value) -> bool,
    ) -> (Option<Value>, Option<AuthError>) {
        let mut hard: Option<AuthError> = None;
        for url in candidates {
            match self.http().get(url).await {
                Ok(reply) if reply.is_success() => {
                    if let Some(value) = reply.json().filter(|v| v.is_object() && accept(v)) {
                        return (Some(value), None);
                    }
                }
                Ok(_) => {}
                Err(e) => {
                    hard.get_or_insert(e);
                }
            }
        }
        (None, hard)
    }

    async fn discover_generic(&self, service_url: &Url) -> Result<Discovery, AuthError> {
        let origin = service_url.origin().ascii_serialization();
        let path = service_url.path().trim_end_matches('/').to_string();
        let well_known = |base: &str, suffix: &str, tail: &str| -> Option<Url> {
            Url::parse(&format!("{base}/.well-known/{suffix}{tail}")).ok()
        };

        // An unauthenticated call makes the service say where its metadata lives. Its
        // answer is only trusted if the address is on the service's own host.
        let mut candidates: Vec<Url> = Vec::new();
        if let Ok(reply) = self.http().probe(service_url).await
            && let Some(link) = reply
                .www_authenticate
                .as_deref()
                .and_then(extract_resource_metadata)
            && let Ok(url) = self.policy().check("resource metadata address", &link)
            && origin_of(&url) == origin_of(service_url)
        {
            candidates.push(url);
        }
        candidates.extend(well_known(&origin, "oauth-protected-resource", &path));
        candidates.extend(well_known(&origin, "oauth-protected-resource", ""));
        let (resource_meta, resource_error) = self.first_json(&candidates, |_| true).await;

        let resource = match resource_meta
            .as_ref()
            .and_then(|m| m.get("resource"))
            .and_then(Value::as_str)
        {
            Some(advertised) if resource_matches(service_url, advertised) => advertised.to_string(),
            Some(_) => {
                return Err(AuthError::Refused(
                    "This service's sign-in information is about a different address than the one you are connecting to, so Nexus stopped."
                        .to_string(),
                ));
            }
            None => resource_string(service_url),
        };

        let issuer_raw = resource_meta
            .as_ref()
            .and_then(|m| strings(m.get("authorization_servers")).into_iter().next())
            .unwrap_or_else(|| origin.clone());
        let issuer = self.policy().check("sign-in server address", &issuer_raw)?;
        let issuer_origin = issuer.origin().ascii_serialization();
        let issuer_path = issuer.path().trim_end_matches('/').to_string();
        let metadata_urls: Vec<Url> = [
            well_known(&issuer_origin, "oauth-authorization-server", &issuer_path),
            well_known(&issuer_origin, "oauth-authorization-server", ""),
            well_known(&issuer_origin, "openid-configuration", &issuer_path),
            Url::parse(&format!(
                "{}/.well-known/openid-configuration",
                issuer.as_str().trim_end_matches('/')
            ))
            .ok(),
        ]
        .into_iter()
        .flatten()
        .collect();
        let (auth_meta, auth_error) = self
            .first_json(&metadata_urls, |m| {
                m.get("authorization_endpoint").is_some()
            })
            .await;
        let Some(meta) = auth_meta else {
            return Err(auth_error.or(resource_error).unwrap_or_else(|| {
                AuthError::Provider(
                    "This service does not publish a sign-in setup Nexus can use.".to_string(),
                )
            }));
        };

        // RFC 8414: the metadata names its own issuer. A different one is not this server.
        if let Some(named) = meta.get("issuer").and_then(Value::as_str)
            && named.trim_end_matches('/') != issuer.as_str().trim_end_matches('/')
        {
            return Err(AuthError::Refused(
                "The sign-in server named a different issuer than the one the service pointed to, so Nexus stopped."
                    .to_string(),
            ));
        }

        let text = |key: &str, missing: &str| -> Result<&str, AuthError> {
            meta.get(key)
                .and_then(Value::as_str)
                .ok_or_else(|| AuthError::Provider(missing.to_string()))
        };
        let authorization_raw = text(
            "authorization_endpoint",
            "This service did not publish a sign-in address.",
        )?;
        let token_raw = text(
            "token_endpoint",
            "This service did not publish a token address.",
        )?;
        let registration_raw = text(
            "registration_endpoint",
            "This service does not allow Nexus to register itself, so it needs a registered app first.",
        )?;
        let authorization = self.policy().check("sign-in address", authorization_raw)?;
        let token = self.policy().check("token address", token_raw)?;
        let registration = self
            .policy()
            .check("registration address", registration_raw)?;
        for (what, endpoint) in [
            ("sign-in address", &authorization),
            ("token address", &token),
            ("registration address", &registration),
        ] {
            self.policy().check_same_host(what, endpoint, &issuer)?;
        }

        if !strings(meta.get("code_challenge_methods_supported"))
            .iter()
            .any(|m| m == "S256")
        {
            return Err(AuthError::NotSupported(
                "This service does not support the secure sign-in (PKCE) Nexus requires."
                    .to_string(),
            ));
        }
        let auth_method =
            auth_method_from(&strings(meta.get("token_endpoint_auth_methods_supported")))?;
        let mut scopes = strings(meta.get("scopes_supported"));
        if scopes.is_empty() {
            scopes = strings(
                resource_meta
                    .as_ref()
                    .and_then(|m| m.get("scopes_supported")),
            );
        }
        let revocation_endpoint = meta
            .get("revocation_endpoint")
            .and_then(Value::as_str)
            .and_then(|raw| self.policy().check("revocation address", raw).ok())
            .filter(|url| {
                self.policy()
                    .check_same_host("revocation address", url, &issuer)
                    .is_ok()
            });
        Ok(Discovery {
            resource,
            authorization_endpoint: authorization,
            token_endpoint: token,
            registration_endpoint: registration,
            revocation_endpoint,
            scope: read_scopes(&scopes).join(" "),
            auth_method,
        })
    }

    /// Register Nexus as a client (no per-service app needed). Returns the client id and,
    /// if the service issued one, a client secret.
    pub(crate) async fn register(
        &self,
        d: &Discovery,
        redirect_uri: &str,
    ) -> Result<(String, Option<String>), AuthError> {
        let mut body = json!({
            "client_name": "Nexus Guard",
            "redirect_uris": [redirect_uri],
            "grant_types": ["authorization_code", "refresh_token"],
            "response_types": ["code"],
            "token_endpoint_auth_method": d.auth_method.as_str(),
        });
        if !d.scope.is_empty() {
            body["scope"] = Value::String(d.scope.clone());
        }
        let reply = self
            .http()
            .post_json(
                &self
                    .policy()
                    .check("registration address", d.registration_endpoint.as_str())?,
                &body,
            )
            .await?;
        if !reply.is_success() {
            return Err(AuthError::Provider(
                "The service did not accept Nexus as a sign-in client. It may only allow approved clients."
                    .to_string(),
            ));
        }
        let unreadable =
            || AuthError::Provider("The service returned something unexpected.".to_string());
        let value = reply.json().ok_or_else(unreadable)?;
        let plain = |key: &str| {
            value
                .get(key)
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty() && s.len() <= 1024 && !s.chars().any(char::is_control))
                .map(str::to_string)
        };
        let client_id = plain("client_id").ok_or_else(|| {
            AuthError::Provider("The service did not register Nexus.".to_string())
        })?;
        Ok((client_id, plain("client_secret")))
    }

    pub(crate) fn token_context(
        &self,
        d: &Discovery,
        client_id: String,
        client_secret: Option<String>,
    ) -> TokenContext {
        TokenContext {
            token_endpoint: d.token_endpoint.to_string(),
            revocation_endpoint: d.revocation_endpoint.as_ref().map(Url::to_string),
            client_id,
            client_secret,
            auth_method: d.auth_method,
            resource: Some(d.resource.clone()),
            scope: (!d.scope.is_empty()).then(|| d.scope.clone()),
            previous_refresh_token: None,
        }
    }
}

/// The link the user opens. `state` and `challenge` are not logged anywhere.
pub(crate) fn authorization_url(
    d: &Discovery,
    client_id: &str,
    redirect_uri: &str,
    challenge: &str,
    state: &str,
) -> String {
    let mut url = d.authorization_endpoint.clone();
    {
        let mut q = url.query_pairs_mut();
        q.append_pair("response_type", "code");
        q.append_pair("client_id", client_id);
        q.append_pair("redirect_uri", redirect_uri);
        q.append_pair("code_challenge", challenge);
        q.append_pair("code_challenge_method", "S256");
        q.append_pair("state", state);
        q.append_pair("resource", &d.resource);
        if !d.scope.is_empty() {
            q.append_pair("scope", &d.scope);
        }
    }
    url.to_string()
}
