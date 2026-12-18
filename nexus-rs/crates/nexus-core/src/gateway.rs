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

use crate::accounts::{Account, AccountStore, tidy};
use crate::audit::{AuditLog, AuditRecord, DEFAULT_MAX_BYTES};
use crate::catalog::{Catalog, Service, ServiceKind};
use crate::config_dir::ConfigPaths;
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
    credential: Option<Secret>,
    decision: Decision,
}

pub struct Gateway<S: SecretStore, P: Provider> {
    paths: ConfigPaths,
    catalog: Catalog,
    secrets: S,
    provider: P,
    audit: AuditLog,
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
            catalog,
            secrets,
            provider,
            audit,
        }
    }

    pub fn with_audit_cap(mut self, max_bytes: u64) -> Self {
        self.audit = AuditLog::new(self.paths.audit(), max_bytes);
        self
    }

    pub fn audit(&self) -> &AuditLog {
        &self.audit
    }

    pub fn catalog(&self) -> &Catalog {
        &self.catalog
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
        match self.clear(req) {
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
        let Some(credential) = cleared.credential else {
            return Outcome::Blocked(Block::new(
                "This account is not signed in. Ask the user to sign in to it in Nexus.",
            ));
        };
        // The account is named once, at the top level. Drop a (matching) `account` from
        // the arguments so the user's Nexus label is not forwarded to the provider.
        let arguments = without_account(&req.arguments);
        match self
            .provider
            .call_tool(&cleared.service, &credential, &req.operation, &arguments)
        {
            Ok(result) => Outcome::Executed(result),
            Err(ProviderError::Unauthorized) => Outcome::Blocked(Block {
                reason: sign_in_again(&cleared.service),
                revoked: true,
            }),
            Err(ProviderError::Failed(message)) => {
                Outcome::Failed(credential.redact(&tidy(&message, 500)))
            }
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
        let resolved = match preflight(req, &store, &self.catalog) {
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
        let credential = if needs_credential {
            match self.secrets.get(&secret_key(&account.service, &account.id)) {
                Ok(Some(credential)) => Some(credential),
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

        let tools: Option<Vec<ToolInfo>> = match (&service.kind, &credential) {
            (ServiceKind::Remote { .. }, Some(credential)) => {
                match self.provider.list_tools(service, credential) {
                    Ok(tools) => Some(tools),
                    Err(ProviderError::Unauthorized) => {
                        let block = Block {
                            reason: sign_in_again(service),
                            revoked: true,
                        };
                        return Err(self.refuse(req, label, block, OpClass::Unknown));
                    }
                    Err(ProviderError::Failed(message)) => {
                        let message = credential.redact(&tidy(&message, 500));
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

fn sign_in_again(service: &Service) -> String {
    format!(
        "{} rejected this account's sign-in. Ask the user to sign in to the account again in Nexus.",
        service.name
    )
}
