//! The gateway: everything between "an agent asked" and "a provider was called", in the
//! order the plan requires.
//!
//! 1. [`preflight`] resolves the service and account and checks the arguments. It is given
//!    no secret store and no provider, so it cannot touch either.
//! 2. The credential is read only after that, and only when a provider will be contacted.
//! 3. The pure [`decide`](crate::policy::decide) rules the call allow or block.
//! 4. The decision is written to the audit log. If an allow cannot be written, the call is
//!    blocked: a crash must not be able to hide a write.
//! 5. Only then is the provider called.
//!
//! A remote service's tool kinds come from its own `tools/list`, so for those the
//! provider is asked for the tool list (after steps 1–2) before the decision; the call
//! itself (`call_tool`) never happens for a block.
//!
//! The [`Provider`] trait is synchronous. The real one (`nexus-mcp`'s `UpstreamProvider`)
//! runs its async MCP client with `Handle::block_on`, and the server calls the gateway from
//! `spawn_blocking`, so the order above is the only thing a provider has to respect.

use std::fmt;

use serde::Serialize;
use serde_json::{Map, Value};
use url::Url;

use crate::accounts::{Account, AccountStore, tidy};
use crate::audit::{AuditLog, AuditRecord, DEFAULT_MAX_BYTES};
use crate::catalog::{Catalog, Service, ServiceKind, resource_matches};
use crate::config_dir::ConfigPaths;
use crate::custom_services::CatalogSource;
use crate::policy::{Decision, OpClass, ToolInfo, Verdict, decide};
use crate::secrets::{Secret, SecretStore, secret_key};

/// Keys that are Nexus internals. An agent cannot steer which credentials are used, so
/// these are refused wherever they appear (top level or inside `arguments`), in any case
/// and with or without `_`/`-`. Provider arguments such as `project_id` pass through.
const REFUSED_KEYS: &[&str] = &["connectionid", "workspacepath"];

fn is_refused_key(key: &str) -> bool {
    let folded: String = key
        .chars()
        .filter(|c| *c != '_' && *c != '-')
        .flat_map(char::to_lowercase)
        .collect();
    REFUSED_KEYS.contains(&folded.as_str())
}

/// A call that was refused, with a reason the agent can relay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Block {
    pub reason: String,
    /// The provider rejected the stored sign-in; the user must sign in again.
    pub revoked: bool,
}

/// On the wire a block is `{"decision":"block","reason":"…"}`, plus `"revoked":true` when
/// the stored sign-in was rejected, as the plan and the Node tools have it.
impl Serialize for Block {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut map = serializer.serialize_map(None)?;
        map.serialize_entry("decision", "block")?;
        map.serialize_entry("reason", &self.reason)?;
        if self.revoked {
            map.serialize_entry("revoked", &true)?;
        }
        map.end()
    }
}

impl Block {
    pub fn new(reason: impl Into<String>) -> Self {
        Block {
            reason: reason.into(),
            revoked: false,
        }
    }
}

/// One `nexus.execute` / `nexus.request_access` call, before anything has been checked.
#[derive(Debug, Clone, PartialEq)]
pub struct ExecuteRequest {
    /// The MCP client's name, for the audit log.
    pub agent: String,
    pub service: String,
    /// The account label the agent named at the top level of the call, if any.
    pub account: Option<String>,
    pub operation: String,
    pub arguments: Value,
    /// Set only by [`Gateway::request_access`]: the audit line is marked as a check, so
    /// the log can tell "asked whether" from "ran".
    pub check: bool,
}

impl ExecuteRequest {
    /// Parse the arguments of a `nexus.execute` tool call.
    ///
    /// The top level may name the account as `account`, `accountId` or `account_id`; two
    /// that disagree block. A top-level `connection_id` or `workspace_path` blocks. Other
    /// unknown top-level keys are ignored.
    pub fn from_tool_args(agent: &str, args: &Value) -> Result<ExecuteRequest, Block> {
        let Some(object) = args.as_object() else {
            return Err(Block::new(
                "The call must be a JSON object with `service`, `operation` and, if needed, `account` and `arguments`.",
            ));
        };
        if object.keys().any(|k| is_refused_key(k)) {
            return Err(refused_block());
        }
        let text = |key: &str| {
            object
                .get(key)
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
        };
        let service = text("service").ok_or_else(|| Block::new("The call needs a `service`."))?;
        let operation =
            text("operation").ok_or_else(|| Block::new("The call needs an `operation`."))?;
        let mut named: Vec<&str> = Vec::new();
        for (key, value) in object {
            if matches!(
                key.to_ascii_lowercase().as_str(),
                "account" | "accountid" | "account_id"
            ) {
                match value.as_str().map(str::trim).filter(|s| !s.is_empty()) {
                    Some(label) => named.push(label),
                    None if value.is_null() => {}
                    None => {
                        return Err(Block::new(
                            "`account` must be the account's label, as text.",
                        ));
                    }
                }
            }
        }
        if named
            .iter()
            .any(|label| !label.eq_ignore_ascii_case(named[0]))
        {
            return Err(Block::new(
                "The call names two different accounts. Name one account.",
            ));
        }
        let arguments = match object.get("arguments") {
            None | Some(Value::Null) => Value::Object(Map::new()),
            Some(other) => other.clone(),
        };
        Ok(ExecuteRequest {
            agent: agent.to_string(),
            service: service.to_string(),
            account: named.first().map(|s| s.to_string()),
            operation: operation.to_string(),
            arguments,
            check: false,
        })
    }
}

fn refused_block() -> Block {
    Block::new(
        "`connection_id` and `workspace_path` are Nexus internals and cannot be set by a call. Name the account with `account` instead.",
    )
}

/// What [`preflight`] found: the one account, and its service.
#[derive(Debug)]
pub struct Resolved<'a> {
    pub account: &'a Account,
    pub service: &'a Service,
}

/// Everything that can be refused without a credential or a provider: argument shape,
/// refused keys, service and account resolution, and the nested `account` check.
///
/// Only the top-level `account` selects the account. An `account` inside `arguments` must
/// equal the resolved label (ignoring case) or the call blocks; any other key, including
/// a provider's own `account_id`, passes through.
pub fn preflight<'a>(
    req: &ExecuteRequest,
    store: &'a AccountStore,
    catalog: &'a Catalog,
) -> Result<Resolved<'a>, Block> {
    let Some(arguments) = req.arguments.as_object() else {
        return Err(Block::new("`arguments` must be a JSON object."));
    };
    if arguments.keys().any(|k| is_refused_key(k)) {
        return Err(refused_block());
    }
    let account = store
        .resolve(catalog, &req.service, req.account.as_deref())
        .map_err(|e| Block::new(e.reason()))?;
    for (key, value) in arguments {
        if key.eq_ignore_ascii_case("account") {
            let matches = value
                .as_str()
                .is_some_and(|named| named.trim().to_lowercase() == account.label.to_lowercase());
            if !matches {
                return Err(Block::new(format!(
                    "`arguments.account` does not match the account this call uses ('{}'). Name the account once, at the top level of the call.",
                    account.label
                )));
            }
        }
    }
    let service = catalog
        .get(&account.service)
        .ok_or_else(|| Block::new("Nexus does not know this account's service."))?;
    Ok(Resolved { account, service })
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderError {
    /// The provider rejected the credential.
    Unauthorized,
    Failed(String),
}

/// The upstream service. Real implementations arrive in M2; tests use a fake.
pub trait Provider: Send + Sync {
    /// The service's current tool list, with each tool's kind.
    fn list_tools(
        &self,
        service: &Service,
        credential: &Secret,
    ) -> Result<Vec<ToolInfo>, ProviderError>;
    fn call_tool(
        &self,
        service: &Service,
        credential: &Secret,
        tool: &str,
        arguments: &Value,
    ) -> Result<Value, ProviderError>;
}

/// Why the gateway is asking for a refresh.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefreshReason {
    /// About to use the credential: renew it only if it is close to expiring.
    Due,
    /// The provider answered 401 to this credential: renew it now.
    Rejected,
}

/// What a refresh found.
#[derive(Debug)]
pub enum RefreshOutcome {
    /// Nothing to do: not due, or this credential cannot be renewed (no refresh token, or
    /// not a token record at all, such as a bare key).
    Unchanged,
    /// A new credential. It is already saved in the keychain under the same key.
    Renewed(Secret),
    /// The provider refused the refresh token itself (for example `invalid_grant`): the
    /// user has to sign in again.
    Revoked,
    /// The refresh could not be done now (network down, provider error). The sign-in may
    /// still be good. The text never contains a credential.
    Failed(String),
}

/// What a refresher needs to renew one account's credential.
pub struct RefreshRequest<'a> {
    pub service: &'a Service,
    /// The keychain key the credential is stored under.
    pub key: &'a str,
    pub secrets: &'a dyn SecretStore,
    /// The credential the gateway holds now.
    pub current: &'a Secret,
    pub reason: RefreshReason,
}

/// Renews credentials. The real one is `nexus-auth`'s `TokenRefresher`.
///
/// An implementation must serialise refreshes of the same key and, inside that lock, read
/// the keychain again: if the stored credential is no longer `current`, another call has
/// already renewed it, so return that one instead of using a refresh token twice (a
/// rotating provider would answer the second use with `invalid_grant`). It must save a
/// renewed credential before it returns [`RefreshOutcome::Renewed`].
pub trait CredentialRefresher: Send + Sync {
    fn refresh(&self, request: &RefreshRequest<'_>) -> RefreshOutcome;
}

/// A provider call that did not succeed, after the refresh attempt.
enum CallError {
    /// The provider still rejects the sign-in (or it cannot be renewed): sign in again.
    Revoked,
    Failed(String),
}

/// The result of `execute`.
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    /// The provider's result.
    Executed(Value),
    Blocked(Block),
    /// Allowed, but the provider failed. The text never contains the credential.
    Failed(String),
}

enum Stop {
    Block(Block, OpClass),
    Failed(String),
}

struct Cleared {
    service: Service,
    /// The credential to use, renewed if it had to be, and the keychain key it lives under.
    credential: Option<(Secret, String)>,
    decision: Decision,
}

pub struct Gateway<S: SecretStore, P: Provider> {
    paths: ConfigPaths,
    catalog: CatalogSource,
    secrets: S,
    provider: P,
    audit: AuditLog,
    refresher: Option<Box<dyn CredentialRefresher>>,
}

impl<S: SecretStore, P: Provider> fmt::Debug for Gateway<S, P> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Gateway")
    }
}

impl<S: SecretStore, P: Provider> Gateway<S, P> {
    pub fn new(paths: ConfigPaths, catalog: Catalog, secrets: S, provider: P) -> Self {
        let audit = AuditLog::new(paths.audit(), DEFAULT_MAX_BYTES);
        Gateway {
            paths,
            catalog: CatalogSource::fixed(catalog),
            secrets,
            provider,
            audit,
            refresher: None,
        }
    }

    /// Renew credentials before they expire, and once when a provider answers 401. Without
    /// one, a 401 is a block with `revoked: true` straight away.
    pub fn with_refresher(mut self, refresher: impl CredentialRefresher + 'static) -> Self {
        self.refresher = Some(Box::new(refresher));
        self
    }

    /// Use the built-in services plus the ones in `added-services.json`, re-read on every
    /// call, so a service added in the app is known to a running server at once. The
    /// `Catalog` given to [`Gateway::new`] is then ignored.
    pub fn with_added_services(mut self) -> Self {
        self.catalog = CatalogSource::with_custom(self.paths.clone());
        self
    }

    pub fn with_audit_cap(mut self, max_bytes: u64) -> Self {
        self.audit = AuditLog::new(self.paths.audit(), max_bytes);
        self
    }

    pub fn audit(&self) -> &AuditLog {
        &self.audit
    }

    /// The catalog as it is now. Take one per request and use it for the whole request.
    pub fn catalog(&self) -> std::sync::Arc<Catalog> {
        self.catalog.current()
    }

    pub fn paths(&self) -> &ConfigPaths {
        &self.paths
    }

    /// The credential store, for callers that only need to know whether a sign-in exists
    /// (`nexus.accounts`). Never hand a [`Secret`] it returns to an agent.
    pub fn secrets(&self) -> &S {
        &self.secrets
    }

    /// `nexus.request_access`: would this call be allowed? Never runs the tool and never
    /// returns a credential.
    pub fn request_access(&self, req: &ExecuteRequest) -> Decision {
        let req = ExecuteRequest {
            check: true,
            ..req.clone()
        };
        match self.clear(&req) {
            Ok(cleared) => cleared.decision,
            Err(Stop::Block(block, class)) => Decision::block(class, block.reason),
            Err(Stop::Failed(message)) => Decision::block(OpClass::Unknown, message),
        }
    }

    /// `nexus.execute`: run the call if the rules allow it, else say why not.
    pub fn execute(&self, req: &ExecuteRequest) -> Outcome {
        let cleared = match self.clear(req) {
            Ok(cleared) => cleared,
            Err(Stop::Block(block, _)) => return Outcome::Blocked(block),
            Err(Stop::Failed(message)) => return Outcome::Failed(message),
        };
        let Some((mut credential, key)) = cleared.credential else {
            return Outcome::Blocked(Block::new(
                "This account is not signed in. Ask the user to sign in to it in Nexus.",
            ));
        };
        // The account is named once, at the top level. Drop a (matching) `account` from
        // the arguments so the user's Nexus label is not forwarded to the provider.
        let arguments = without_account(&req.arguments);
        let result = self.call_with_refresh(&cleared.service, &key, &mut credential, |c| {
            self.provider
                .call_tool(&cleared.service, c, &req.operation, &arguments)
        });
        match result {
            Ok(result) => Outcome::Executed(result),
            Err(CallError::Revoked) => Outcome::Blocked(Block {
                reason: sign_in_again(&cleared.service),
                revoked: true,
            }),
            Err(CallError::Failed(message)) => {
                Outcome::Failed(credential.redact(&tidy(&message, 500)))
            }
        }
    }

    /// Run `op`; on a 401, renew the credential once and run it once more. A second 401,
    /// or a refresh token the provider refuses, is [`CallError::Revoked`]. A refresh that
    /// could not be done (network, provider error) is a failure, not a revoked sign-in.
    fn call_with_refresh<T>(
        &self,
        service: &Service,
        key: &str,
        credential: &mut Secret,
        op: impl Fn(&Secret) -> Result<T, ProviderError>,
    ) -> Result<T, CallError> {
        match op(credential) {
            Ok(value) => return Ok(value),
            Err(ProviderError::Failed(message)) => return Err(CallError::Failed(message)),
            Err(ProviderError::Unauthorized) => {}
        }
        let Some(refresher) = &self.refresher else {
            return Err(CallError::Revoked);
        };
        let outcome = refresher.refresh(&RefreshRequest {
            service,
            key,
            secrets: &self.secrets,
            current: credential,
            reason: RefreshReason::Rejected,
        });
        match outcome {
            RefreshOutcome::Renewed(renewed) => *credential = renewed,
            RefreshOutcome::Unchanged | RefreshOutcome::Revoked => return Err(CallError::Revoked),
            RefreshOutcome::Failed(message) => {
                return Err(CallError::Failed(format!(
                    "{} did not accept the saved sign-in, and Nexus could not renew it just now ({message}). Try again in a moment.",
                    service.name
                )));
            }
        }
        match op(credential) {
            Ok(value) => Ok(value),
            Err(ProviderError::Unauthorized) => Err(CallError::Revoked),
            Err(ProviderError::Failed(message)) => Err(CallError::Failed(message)),
        }
    }

    /// Renew a credential that is close to expiring, before it is used. Never fails the
    /// call: if the refresh cannot be done the old credential is tried, and a 401 then
    /// takes the refresh-on-rejection path.
    fn renew_if_due(&self, service: &Service, key: &str, credential: Secret) -> Secret {
        let Some(refresher) = &self.refresher else {
            return credential;
        };
        let outcome = refresher.refresh(&RefreshRequest {
            service,
            key,
            secrets: &self.secrets,
            current: &credential,
            reason: RefreshReason::Due,
        });
        match outcome {
            RefreshOutcome::Renewed(renewed) => renewed,
            _ => credential,
        }
    }

    fn record(
        &self,
        req: &ExecuteRequest,
        account: Option<&str>,
        decision: Verdict,
        reason: &str,
    ) -> std::io::Result<()> {
        self.audit.append(&AuditRecord {
            agent: req.agent.clone(),
            service: req.service.trim().to_lowercase(),
            account: account.map(str::to_string),
            operation: req.operation.clone(),
            decision,
            reason: reason.to_string(),
            check: req.check,
        })
    }

    /// Audit a refusal and build the stop. A refusal that cannot be logged is still a refusal.
    fn refuse(
        &self,
        req: &ExecuteRequest,
        account: Option<&str>,
        block: Block,
        class: OpClass,
    ) -> Stop {
        let _ = self.record(req, account, Verdict::Block, &block.reason);
        Stop::Block(block, class)
    }

    /// Steps 1–4: resolve, read the credential, ask a remote service for its tool list,
    /// decide, audit. The credential is checked for a native service too, so
    /// `request_access` never says allow for an account that `execute` would refuse as
    /// not signed in; reading the keychain is not provider contact.
    fn clear(&self, req: &ExecuteRequest) -> Result<Cleared, Stop> {
        let store = match AccountStore::open(&self.paths) {
            Ok(store) => store,
            Err(e) => {
                return Err(self.refuse(
                    req,
                    req.account.as_deref(),
                    Block::new(e.to_string()),
                    OpClass::Unknown,
                ));
            }
        };
        let catalog = self.catalog.current();
        let resolved = match preflight(req, &store, &catalog) {
            Ok(resolved) => resolved,
            Err(block) => {
                return Err(self.refuse(req, req.account.as_deref(), block, OpClass::Unknown));
            }
        };
        let (account, service) = (resolved.account, resolved.service);
        let label = Some(account.label.as_str());

        let needs_credential = match service.kind {
            ServiceKind::NoAddress => false,
            ServiceKind::Native(_) => true,
            ServiceKind::Remote { .. } => true,
        };
        let credential: Option<(Secret, String)> = if needs_credential {
            let key = secret_key(&account.service, &account.id);
            match self.secrets.get(&key) {
                Ok(Some(credential)) => {
                    // Before anything is renewed or sent: is this sign-in for the address
                    // the service has now?
                    if !fits_address(&catalog, service, &credential) {
                        return Err(self.refuse(
                            req,
                            label,
                            Block::new(WRONG_ADDRESS),
                            OpClass::Unknown,
                        ));
                    }
                    let credential = self.renew_if_due(service, &key, credential);
                    Some((credential, key))
                }
                Ok(None) => {
                    let reason = format!(
                        "Account '{}' is not signed in. Ask the user to sign in to it in Nexus.",
                        account.label
                    );
                    return Err(self.refuse(req, label, Block::new(reason), OpClass::Unknown));
                }
                Err(e) => {
                    return Err(self.refuse(
                        req,
                        label,
                        Block::new(e.to_string()),
                        OpClass::Unknown,
                    ));
                }
            }
        } else {
            None
        };

        let mut credential = credential;
        let tools: Option<Vec<ToolInfo>> = match (&service.kind, credential.as_mut()) {
            (ServiceKind::Remote { .. }, Some((secret, key))) => {
                let listed = self.call_with_refresh(service, key, secret, |c| {
                    self.provider.list_tools(service, c)
                });
                match listed {
                    Ok(tools) => Some(tools),
                    Err(CallError::Revoked) => {
                        let block = Block {
                            reason: sign_in_again(service),
                            revoked: true,
                        };
                        return Err(self.refuse(req, label, block, OpClass::Unknown));
                    }
                    Err(CallError::Failed(message)) => {
                        let message = secret.redact(&tidy(&message, 500));
                        let _ = self.record(
                            req,
                            label,
                            Verdict::Block,
                            &format!("{} did not list its tools", service.name),
                        );
                        return Err(Stop::Failed(message));
                    }
                }
            }
            _ => None,
        };
        let tool = tools
            .as_deref()
            .and_then(|tools| tools.iter().find(|t| t.name == req.operation));

        let decision = decide(service, &account.label, &req.operation, tool, account.mode);
        if decision.verdict == Verdict::Block {
            return Err(self.refuse(req, label, Block::new(decision.reason), decision.class));
        }
        if self
            .record(req, label, Verdict::Allow, &decision.reason)
            .is_err()
        {
            let block = Block::new(
                "Nexus could not write its activity log, so it did not run this. Ask the user to check that Nexus's folder is writable.",
            );
            return Err(Stop::Block(block, OpClass::Unknown));
        }
        Ok(Cleared {
            service: service.clone(),
            credential,
            decision,
        })
    }
}

fn without_account(arguments: &Value) -> Value {
    match arguments.as_object() {
        Some(object) => Value::Object(
            object
                .iter()
                .filter(|(key, _)| !key.eq_ignore_ascii_case("account"))
                .map(|(key, value)| (key.clone(), value.clone()))
                .collect(),
        ),
        None => arguments.clone(),
    }
}

/// What an agent is told when an account's sign-in was made for another address than the
/// one its service has now. Fixed words: no address, no token.
pub const WRONG_ADDRESS: &str = "This account was signed in for a different address than the one this service has now. Sign in again.";

/// Was this saved sign-in made for the address the service has now?
///
/// A user-added service's address is in `added-services.json`, which any process of the
/// same user can edit. Without this check, editing a service's address would make Nexus
/// send an account's bearer token to the new address. The token record names the address it
/// was issued for (`resource`); it must match the current one by the rule `nexus-auth` used
/// at sign-in. A record with no `resource` is refused for an added service and allowed for
/// a shipped one (their addresses are compiled in, and older records predate the field).
/// Native services have fixed addresses and are not checked.
fn fits_address(catalog: &Catalog, service: &Service, credential: &Secret) -> bool {
    let ServiceKind::Remote { mcp_url } = &service.kind else {
        return true;
    };
    let recorded = serde_json::from_str::<Value>(credential.expose().trim())
        .ok()
        .and_then(|record| {
            record
                .get("resource")
                .and_then(Value::as_str)
                .map(str::to_string)
        });
    let Some(recorded) = recorded else {
        return !catalog.is_added(&service.id);
    };
    let Ok(mut current) = Url::parse(mcp_url) else {
        return false;
    };
    current.set_query(None);
    current.set_fragment(None);
    resource_matches(&current, &recorded)
}

fn sign_in_again(service: &Service) -> String {
    format!(
        "{} rejected this account's sign-in. Ask the user to sign in to the account again in Nexus.",
        service.name
    )
}
