//! The tools an agent sees, and what each call does. No networking and no MCP types here:
//! a call goes in as a tool name and a JSON object, and comes out as a `CallToolResult`
//! shaped JSON value, so the whole surface can be tested without a server.
//!
//! - Listed, canonical: `nexus.accounts`, `nexus.request_access`, `nexus.execute`.
//! - Hidden but callable: the underscore forms (`nexus_execute`, for clients that dislike
//!   dots) and `<service>__<tool>` shortcuts, which require an `account` argument.
//!
//! Every path ends in `nexus-core`'s gateway, which decides allow or block.

use std::collections::BTreeSet;

use nexus_core::accounts::AccountStore;
use nexus_core::catalog::ServiceKind;
use nexus_core::gateway::{Block, ExecuteRequest, Gateway, Outcome, Provider};
use nexus_core::secrets::{SecretStore, secret_key};
use serde_json::{Map, Value, json};

pub const ACCOUNTS: &str = "nexus.accounts";
pub const REQUEST_ACCESS: &str = "nexus.request_access";
pub const EXECUTE: &str = "nexus.execute";

/// What the server tells every client at `initialize`.
pub const INSTRUCTIONS: &str = "Nexus holds the user's signed-in accounts for many services. You never see a credential. \
Call nexus.accounts to see which accounts exist, then name the account on every call: nexus.execute with service, account, operation and arguments. \
nexus.request_access asks whether a call would be allowed without running it. \
A block is final: relay its reason to the user and do not retry. You cannot add or sign in an account; ask the user to do that in Nexus.";

/// The three canonical tools, as `tools/list` returns them.
pub fn tool_definitions() -> Vec<Value> {
    let call_properties = json!({
        "service": {"type": "string", "description": "The service id, for example github or supabase. nexus.accounts lists them."},
        "account": {"type": "string", "description": "The account label to use, as nexus.accounts shows it. Required unless the service has exactly one account."},
        "operation": {"type": "string", "description": "The service's own tool name, for example list_tables."},
        "arguments": {"type": "object", "description": "The arguments for that tool, as the service defines them.", "additionalProperties": true}
    });
    vec![
        json!({
            "name": ACCOUNTS,
            "description": "List the user's accounts per service with their mode (read-only or safe-writes) and whether they are signed in. For a service with no account it says so: ask the user to open Nexus and add one. Never returns a credential.",
            "inputSchema": {
                "type": "object",
                "properties": {"service": {"type": "string", "description": "Only this service."}},
                "additionalProperties": false
            },
            "annotations": {"title": "List accounts", "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
        }),
        json!({
            "name": REQUEST_ACCESS,
            "description": "Ask whether a call would be allowed, without running it. Returns allow or block with a reason. Never returns a credential.",
            "inputSchema": {
                "type": "object",
                "properties": call_properties,
                "required": ["service", "operation"],
                "additionalProperties": false
            },
            "annotations": {"title": "Check access", "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
        }),
        json!({
            "name": EXECUTE,
            "description": "Run a tool of a service as one of the user's accounts and return the service's result, or a block with a reason. Name the account on every call. Nexus never runs destructive tools, and runs writes only for accounts the user switched to safe-writes.",
            "inputSchema": {
                "type": "object",
                "properties": call_properties,
                "required": ["service", "operation"],
                "additionalProperties": false
            },
            "annotations": {"title": "Run a tool", "readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": true}
        }),
    ]
}

/// Which tool a name means.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Accounts,
    RequestAccess,
    Execute,
    /// `<service>__<tool>`
    Alias {
        service: String,
        tool: String,
    },
}

/// Match the canonical dotted names and their underscore aliases first; only then split a
/// `<service>__<tool>` shortcut at the first `__`.
pub fn parse_tool_name(name: &str) -> Option<Target> {
    match name {
        "nexus.accounts" | "nexus_accounts" => return Some(Target::Accounts),
        "nexus.request_access" | "nexus_request_access" => return Some(Target::RequestAccess),
        "nexus.execute" | "nexus_execute" => return Some(Target::Execute),
        _ => {}
    }
    let (service, tool) = name.split_once("__")?;
    if service.is_empty() || tool.is_empty() {
        return None;
    }
    Some(Target::Alias {
        service: service.to_string(),
        tool: tool.to_string(),
    })
}

fn text_result(text: String, is_error: bool) -> Value {
    json!({"content": [{"type": "text", "text": text}], "isError": is_error})
}

fn json_result(value: &Value, is_error: bool) -> Value {
    text_result(value.to_string(), is_error)
}

fn block_result(block: &Block) -> Value {
    let value = serde_json::to_value(block).unwrap_or_else(|_| json!({"decision": "block"}));
    json_result(&value, true)
}

/// Run one tool call. Blocking: the gateway reads files, the keychain and calls the
/// provider, so a server runs this off its async threads.
///
/// `None` when the name is not one of Nexus's tools.
pub fn call<S: SecretStore, P: Provider>(
    gateway: &Gateway<S, P>,
    agent: &str,
    name: &str,
    arguments: Option<&Map<String, Value>>,
) -> Option<Value> {
    let target = parse_tool_name(name)?;
    let empty = Map::new();
    let arguments = arguments.unwrap_or(&empty);
    Some(match target {
        Target::Accounts => accounts_reply(gateway, arguments),
        Target::RequestAccess => {
            match ExecuteRequest::from_tool_args(agent, &Value::Object(arguments.clone())) {
                Ok(request) => json_result(
                    &serde_json::to_value(gateway.request_access(&request)).unwrap_or(Value::Null),
                    false,
                ),
                Err(block) => {
                    json_result(&json!({"decision": "block", "reason": block.reason}), false)
                }
            }
        }
        Target::Execute => {
            match ExecuteRequest::from_tool_args(agent, &Value::Object(arguments.clone())) {
                Ok(request) => execute_reply(gateway, &request),
                Err(block) => block_result(&block),
            }
        }
        Target::Alias { service, tool } => match alias_request(agent, &service, &tool, arguments) {
            Ok(request) => execute_reply(gateway, &request),
            Err(block) => block_result(&block),
        },
    })
}

fn execute_reply<S: SecretStore, P: Provider>(
    gateway: &Gateway<S, P>,
    request: &ExecuteRequest,
) -> Value {
    match gateway.execute(request) {
        Outcome::Executed(result) if result.is_object() => result,
        Outcome::Executed(other) => json_result(&other, false),
        Outcome::Blocked(block) => block_result(&block),
        Outcome::Failed(message) => text_result(message, true),
    }
}

/// `<service>__<tool>` takes the same path as `nexus.execute`, but the account must be
/// named, even when the service has only one: the shortcut has no other way to say it.
/// Only the key `account` selects the account; every other argument is the provider's.
fn alias_request(
    agent: &str,
    service: &str,
    tool: &str,
    arguments: &Map<String, Value>,
) -> Result<ExecuteRequest, Block> {
    let mut account = None;
    let mut rest = Map::new();
    for (key, value) in arguments {
        if key.eq_ignore_ascii_case("account") {
            account = Some(value.clone());
        } else {
            rest.insert(key.clone(), value.clone());
        }
    }
    let named = account
        .as_ref()
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|label| !label.is_empty());
    let Some(label) = named else {
        return Err(Block::new(format!(
            "{service}__{tool} needs an `account` argument naming the account to use. Call nexus.accounts to see the account labels."
        )));
    };
    let call = json!({"service": service, "operation": tool, "account": label, "arguments": rest});
    ExecuteRequest::from_tool_args(agent, &call)
}

fn accounts_reply<S: SecretStore, P: Provider>(
    gateway: &Gateway<S, P>,
    arguments: &Map<String, Value>,
) -> Value {
    let catalog = gateway.catalog();
    let store = match AccountStore::open(gateway.paths()) {
        Ok(store) => store,
        Err(e) => return text_result(e.to_string(), true),
    };
    let asked = arguments
        .get("service")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let only = match asked {
        Some(id) => match catalog.get(id) {
            Some(service) => Some(service.id.clone()),
            None => {
                let ids: Vec<&str> = catalog.services().map(|s| s.id.as_str()).collect();
                return json_result(
                    &json!({
                        "accounts": [],
                        "message": format!("Nexus does not know a service called '{}'. Known services: {}.", id.chars().take(64).collect::<String>(), ids.join(", ")),
                    }),
                    false,
                );
            }
        },
        None => None,
    };

    let mut rows: Vec<&nexus_core::accounts::Account> = store
        .accounts()
        .iter()
        .filter(|a| only.as_deref().is_none_or(|id| a.service == id))
        .collect();
    rows.sort_by_key(|a| (a.service.clone(), a.label.to_lowercase()));
    let accounts: Vec<Value> = rows
        .iter()
        .map(|a| {
            let service = catalog.get(&a.service);
            let status = match service.map(|s| &s.kind) {
                Some(ServiceKind::NoAddress) => "no-address",
                _ => match gateway.secrets().get(&secret_key(&a.service, &a.id)) {
                    Ok(Some(_)) => "signed-in",
                    Ok(None) => "not-signed-in",
                    Err(_) => "keychain-unavailable",
                },
            };
            json!({
                "service": a.service,
                "service_name": service.map(|s| s.name.as_str()).unwrap_or(&a.service),
                "account": a.label,
                "mode": a.mode.as_str(),
                "status": status,
            })
        })
        .collect();

    let with_accounts: BTreeSet<&str> = store
        .accounts()
        .iter()
        .map(|a| a.service.as_str())
        .collect();
    let mut reply = Map::new();
    reply.insert("accounts".into(), Value::Array(accounts));
    match &only {
        Some(id) => {
            if !with_accounts.contains(id.as_str()) {
                let name = catalog
                    .get(id)
                    .map(|s| s.name.clone())
                    .unwrap_or_else(|| id.clone());
                reply.insert(
                    "message".into(),
                    json!(format!(
                        "{name} has no account yet. Ask the user to open Nexus and add an account for {name}. You cannot add or sign in an account yourself."
                    )),
                );
            }
        }
        None => {
            let without: Vec<&str> = catalog
                .services()
                .map(|s| s.id.as_str())
                .filter(|id| !with_accounts.contains(id))
                .collect();
            reply.insert("services_without_an_account".into(), json!(without));
            reply.insert(
                "note".into(),
                json!("Name the account on every call. For a service with no account, ask the user to open Nexus and add one; you cannot add or sign in an account yourself."),
            );
        }
    }
    json_result(&Value::Object(reply), false)
}
