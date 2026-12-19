//! What an agent may do. Ported from `mcp/guard-policy.mjs` and `mcp/providers.mjs`,
//! without the environment/production axis and without the Guard overrides and cost axis.
//!
//! Every decision is `allow` or `block`; there is no approval step because nothing could
//! resolve one. A block carries a reason an agent can relay to the user.
//!
//! - Native Supabase and GitHub are allowlist-only: only the fixed read tools allow, and
//!   anything else (destructive, unlabelled, unknown or sensitive by name) blocks in every
//!   mode, so switching an account to safe-writes changes nothing for them.
//! - Remote services follow the service's own annotations (`readOnlyHint`,
//!   `destructiveHint`), not the tool's name: a read allows, a write allows only when the
//!   account is in `safe-writes` mode, and a destructive or unannotated tool never
//!   allows. A tool the service labels read-only runs whatever it is called (the accepted
//!   annotation-trust risk in `SECURITY.md`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::catalog::{Service, ServiceKind};

/// What an account may do through Nexus. Set only in the app.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    #[default]
    ReadOnly,
    SafeWrites,
}

impl Mode {
    pub fn as_str(self) -> &'static str {
        match self {
            Mode::ReadOnly => "read-only",
            Mode::SafeWrites => "safe-writes",
        }
    }

    /// A stored value counts as `safe-writes` only when it is exactly that string.
    /// Anything else, however close, means read-only.
    pub fn from_stored(value: &Value) -> Mode {
        if value.as_str() == Some("safe-writes") {
            Mode::SafeWrites
        } else {
            Mode::ReadOnly
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Allow,
    Block,
}

/// What an operation is, by name or by what the service says about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OpClass {
    Read,
    Write,
    Destructive,
    Sensitive,
    Unknown,
}

impl OpClass {
    pub const ALL: [OpClass; 5] = [
        OpClass::Read,
        OpClass::Write,
        OpClass::Destructive,
        OpClass::Sensitive,
        OpClass::Unknown,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            OpClass::Read => "read",
            OpClass::Write => "write",
            OpClass::Destructive => "destructive",
            OpClass::Sensitive => "sensitive",
            OpClass::Unknown => "unknown",
        }
    }
}

/// On the wire the verdict is the field `decision`, as in the plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Decision {
    #[serde(rename = "decision")]
    pub verdict: Verdict,
    pub reason: String,
    pub class: OpClass,
}

impl Decision {
    pub fn allow(class: OpClass, reason: impl Into<String>) -> Self {
        Decision {
            verdict: Verdict::Allow,
            reason: reason.into(),
            class,
        }
    }

    pub fn block(class: OpClass, reason: impl Into<String>) -> Self {
        Decision {
            verdict: Verdict::Block,
            reason: reason.into(),
            class,
        }
    }

    pub fn is_allow(&self) -> bool {
        self.verdict == Verdict::Allow
    }
}

// ---- classify (name based; advice for messages, never a grant) -------------------------

/// The Supabase read tools, which `classify` must call reads even where a write-looking
/// suffix (`get_edge_function`) would say otherwise.
/// How the reason of a write that was let through starts, so the panel can mark the log
/// lines that ran only because an account is on safe-writes. Display only: nothing decides
/// anything from it.
pub const SAFE_WRITES_ALLOWED_REASON: &str = "write allowed";

const KNOWN_READS: &[&str] = crate::catalog::SUPABASE_READ_TOOLS;

const SENSITIVE: &[&str] = &[
    "token",
    "secret",
    "password",
    "private_key",
    "private-key",
    "privatekey",
    "credential",
    "auth",
    "api_key",
    "api-key",
    "apikey",
];
const DESTRUCTIVE: &[&str] = &[
    "apply_migration",
    "delete_",
    "drop_",
    "truncate",
    "destroy",
    "remove_",
    "pause_project",
    "restore_project",
    "deregister",
    "revoke",
];
const WRITE_PREFIX: &[&str] = &[
    "create_",
    "update_",
    "insert_",
    "upsert_",
    "execute_sql",
    "run_",
    "apply_",
];
const WRITE_SUFFIX: &[&str] = &["_branch", "_migration", "_function"];
const READ_PREFIX: &[&str] = &["list_", "get_", "search_", "describe_", "show_"];

/// Classify an operation by its name. Sensitive names win over read and write prefixes
/// (`get_secret` is sensitive). An unrecognised name is `Unknown`.
pub fn classify(operation: &str) -> OpClass {
    let op = operation.trim().to_lowercase();
    if op.is_empty() {
        return OpClass::Unknown;
    }
    if KNOWN_READS.contains(&op.as_str()) {
        return OpClass::Read;
    }
    if SENSITIVE.iter().any(|p| op.contains(p)) {
        return OpClass::Sensitive;
    }
    if DESTRUCTIVE.iter().any(|p| op.contains(p)) {
        return OpClass::Destructive;
    }
    if WRITE_PREFIX.iter().any(|p| op.starts_with(p))
        || WRITE_SUFFIX.iter().any(|s| op.ends_with(s))
    {
        return OpClass::Write;
    }
    if READ_PREFIX.iter().any(|p| op.starts_with(p)) {
        return OpClass::Read;
    }
    OpClass::Unknown
}

// ---- remote tool kinds (from MCP annotations) -------------------------------------------

/// What a remote tool says about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ToolKind {
    /// Declares itself read-only and not destructive.
    Read,
    /// Changes data but explicitly says it is not destructive.
    Write,
    /// Anything else, including a tool with no annotations (the MCP default).
    Destructive,
}

/// Read a remote tool's kind from its `tools/list` descriptor. Only JSON booleans count:
/// `"readOnlyHint": "true"` is not a hint.
pub fn remote_tool_kind(tool: &Value) -> ToolKind {
    let Some(annotations) = tool.get("annotations").and_then(Value::as_object) else {
        return ToolKind::Destructive;
    };
    let hint = |name: &str| annotations.get(name).and_then(Value::as_bool);
    if hint("readOnlyHint") == Some(true) {
        return if hint("destructiveHint") == Some(true) {
            ToolKind::Destructive
        } else {
            ToolKind::Read
        };
    }
    if hint("destructiveHint") == Some(false) {
        ToolKind::Write
    } else {
        ToolKind::Destructive
    }
}

/// One tool in a remote service's current tool list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolInfo {
    pub name: String,
    pub kind: ToolKind,
}

impl ToolInfo {
    pub fn new(name: impl Into<String>, kind: ToolKind) -> Self {
        ToolInfo {
            name: name.into(),
            kind,
        }
    }

    /// `None` when the descriptor has no usable name.
    pub fn from_json(tool: &Value) -> Option<ToolInfo> {
        let name = tool.get("name")?.as_str().filter(|n| !n.is_empty())?;
        Some(ToolInfo::new(name, remote_tool_kind(tool)))
    }
}

// ---- the decision -----------------------------------------------------------------------

/// Decide one call. Pure: it reads no file and contacts nothing.
///
/// `tool` is the operation's entry in the service's current tool list, or `None` when
/// it is not there (then it blocks). It is ignored for native services, which are decided
/// by their fixed allowlist.
pub fn decide(
    service: &Service,
    account_label: &str,
    operation: &str,
    tool: Option<&ToolInfo>,
    mode: Mode,
) -> Decision {
    let name = &service.name;
    match &service.kind {
        ServiceKind::NoAddress => Decision::block(
            OpClass::Unknown,
            format!(
                "{name} has no address Nexus can contact, so this was not run. Ask the user to check the service in Nexus."
            ),
        ),
        ServiceKind::Native(native) => {
            if native.read_tools().contains(&operation) {
                Decision::allow(OpClass::Read, format!("read tool on the {name} list"))
            } else {
                Decision::block(
                    classify(operation),
                    format!(
                        "Nexus only runs the read tools it has reviewed for {name}, and '{operation}' is not one of them. It was not run."
                    ),
                )
            }
        }
        ServiceKind::Remote { .. } => {
            let Some(tool) = tool else {
                return Decision::block(
                    OpClass::Unknown,
                    format!("'{operation}' is not a tool {name} offers right now. It was not run."),
                );
            };
            match (tool.kind, mode) {
                (ToolKind::Read, _) => Decision::allow(OpClass::Read, "read-only tool"),
                (ToolKind::Write, Mode::SafeWrites) => Decision::allow(
                    OpClass::Write,
                    format!(
                        "{SAFE_WRITES_ALLOWED_REASON}: account '{account_label}' is set to safe-writes"
                    ),
                ),
                (ToolKind::Write, Mode::ReadOnly) => Decision::block(
                    OpClass::Write,
                    format!(
                        "This changes data and account '{account_label}' is read-only. Ask the user to switch it to safe-writes in Nexus. It was not run."
                    ),
                ),
                (ToolKind::Destructive, _) => Decision::block(
                    OpClass::Destructive,
                    format!(
                        "'{operation}' may delete or change data in ways that cannot be undone, or does not say. Nexus never runs it. It was not run."
                    ),
                ),
            }
        }
    }
}
