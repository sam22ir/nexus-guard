//! The five coding agents Nexus knows: whether each looks installed, which audit-log names
//! count as that agent, and the exact configuration to connect it.
//!
//! Nothing here writes an agent's config: writing it, and registering the login service, is
//! the next milestone. The snippets are for the user to copy.

use std::path::{Path, PathBuf};

use serde_json::json;

use nexus_core::audit::AuditEntry;

/// What the snippet shows where the access token goes. The real token is only put in the
/// text that is copied.
pub const TOKEN_PLACEHOLDER: &str = "<access token>";

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AgentId {
    ClaudeCode,
    Codex,
    OpenCode,
    Cursor,
    GeminiCli,
}

impl AgentId {
    pub const ALL: [AgentId; 5] = [
        AgentId::ClaudeCode,
        AgentId::Codex,
        AgentId::OpenCode,
        AgentId::Cursor,
        AgentId::GeminiCli,
    ];

    pub fn name(self) -> &'static str {
        match self {
            AgentId::ClaudeCode => "Claude Code",
            AgentId::Codex => "Codex",
            AgentId::OpenCode => "OpenCode",
            AgentId::Cursor => "Cursor",
            AgentId::GeminiCli => "Gemini CLI",
        }
    }

    /// Program names looked for on `PATH`.
    fn programs(self) -> &'static [&'static str] {
        match self {
            AgentId::ClaudeCode => &["claude"],
            AgentId::Codex => &["codex"],
            AgentId::OpenCode => &["opencode"],
            AgentId::Cursor => &["cursor", "cursor-agent"],
            AgentId::GeminiCli => &["gemini"],
        }
    }

    /// Files and folders in the home folder that only exist once the agent has run.
    fn home_markers(self) -> &'static [&'static str] {
        match self {
            AgentId::ClaudeCode => &[".claude.json", ".claude"],
            AgentId::Codex => &[".codex"],
            AgentId::OpenCode => &[".config/opencode", ".local/share/opencode"],
            AgentId::Cursor => &[".cursor"],
            AgentId::GeminiCli => &[".gemini"],
        }
    }

    /// Desktop-app locations (macOS and Windows installs that put nothing on `PATH`).
    fn app_markers(self) -> &'static [&'static str] {
        match self {
            AgentId::Cursor => &["Cursor.app", "Cursor"],
            _ => &[],
        }
    }

    /// Lowercase fragments of the name an agent sends at `initialize` (`clientInfo.name`,
    /// which is what the audit log's `agent` field holds). UNVERIFIED: no real agent has
    /// been run against `nexus serve` yet, so these are the names the agents are expected to
    /// send, matched loosely.
    fn audit_fragments(self) -> &'static [&'static str] {
        match self {
            AgentId::ClaudeCode => &["claude"],
            AgentId::Codex => &["codex"],
            AgentId::OpenCode => &["opencode"],
            AgentId::Cursor => &["cursor"],
            AgentId::GeminiCli => &["gemini"],
        }
    }

    pub fn matches_audit_name(self, agent_field: &str) -> bool {
        let lower = agent_field.to_lowercase();
        self.audit_fragments().iter().any(|f| lower.contains(f))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedAgent {
    pub id: AgentId,
    pub installed: bool,
    /// What was found, in words: "claude on PATH", "~/.codex exists", or "not found".
    pub found: String,
}

/// Where to look. Injected so a test can use a temporary home folder and `PATH`.
#[derive(Debug, Clone, Default)]
pub struct AgentEnv {
    pub home: Option<PathBuf>,
    pub path_dirs: Vec<PathBuf>,
    /// Folders that hold desktop apps: `/Applications`, `%LOCALAPPDATA%\Programs`.
    pub app_dirs: Vec<PathBuf>,
}

impl AgentEnv {
    pub fn from_process() -> AgentEnv {
        let var = |name: &str| std::env::var_os(name).map(PathBuf::from);
        let home = var("HOME").or_else(|| var("USERPROFILE"));
        let path_dirs = std::env::var_os("PATH")
            .map(|p| std::env::split_paths(&p).collect())
            .unwrap_or_default();
        let mut app_dirs = vec![PathBuf::from("/Applications")];
        if let Some(local) = var("LOCALAPPDATA") {
            app_dirs.push(local.join("Programs"));
        }
        AgentEnv {
            home,
            path_dirs,
            app_dirs,
        }
    }
}

fn on_path(env: &AgentEnv, program: &str) -> bool {
    let suffixes: &[&str] = if cfg!(windows) {
        &["", ".exe", ".cmd", ".bat"]
    } else {
        &[""]
    };
    env.path_dirs.iter().any(|dir| {
        suffixes
            .iter()
            .any(|suffix| is_file(&dir.join(format!("{program}{suffix}"))))
    })
}

fn is_file(path: &Path) -> bool {
    path.is_file()
}

pub fn detect(env: &AgentEnv) -> Vec<DetectedAgent> {
    AgentId::ALL
        .iter()
        .map(|&id| {
            let mut found = None;
            if let Some(program) = id.programs().iter().find(|p| on_path(env, p)) {
                found = Some(format!("`{program}` is on your PATH"));
            }
            if found.is_none()
                && let Some(home) = &env.home
                && let Some(marker) = id.home_markers().iter().find(|m| home.join(m).exists())
            {
                found = Some(format!("~/{marker} exists"));
            }
            if found.is_none()
                && let Some(app) = id
                    .app_markers()
                    .iter()
                    .find(|m| env.app_dirs.iter().any(|d| d.join(m).exists()))
            {
                found = Some(format!("{app} is installed"));
            }
            DetectedAgent {
                id,
                installed: found.is_some(),
                found: found.unwrap_or_else(|| "not found on this computer".to_string()),
            }
        })
        .collect()
}

/// How many calls the audit log shows for an agent, and when the last one was.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CallSummary {
    pub calls: usize,
    pub last_ts: Option<String>,
}

pub fn call_summary(entries: &[AuditEntry], id: AgentId) -> CallSummary {
    let mut summary = CallSummary::default();
    for entry in entries.iter().filter(|e| id.matches_audit_name(&e.agent)) {
        summary.calls += 1;
        // Timestamps are RFC 3339 in UTC, so the text order is the time order.
        if summary.last_ts.as_ref().is_none_or(|last| entry.ts > *last) {
            summary.last_ts = Some(entry.ts.clone());
        }
    }
    summary
}

/// The text to put into an agent's configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Snippet {
    /// Which file it belongs in, in words.
    pub file: &'static str,
    pub body: String,
    pub note: Option<&'static str>,
}

/// Build the snippet. `token` is [`TOKEN_PLACEHOLDER`] for what is shown and the real token
/// for what is copied. Every form is a config file, never `claude mcp add --header`, which
/// would put the token on a command line and in shell history.
pub fn snippet(agent: AgentId, url: &str, token: &str) -> Snippet {
    let bearer = format!("Bearer {token}");
    let pretty = |value: serde_json::Value| {
        serde_json::to_string_pretty(&value).unwrap_or_else(|_| "{}".to_string())
    };
    match agent {
        AgentId::ClaudeCode => Snippet {
            file: "~/.claude.json (add to the top-level \"mcpServers\")",
            body: pretty(json!({
                "mcpServers": { "nexus": {
                    "type": "http", "url": url, "headers": { "Authorization": bearer }
                }}
            })),
            note: Some("Merge this into the file; do not replace it."),
        },
        AgentId::Codex => Snippet {
            file: "~/.codex/config.toml",
            body: format!(
                "[mcp_servers.nexus]\nurl = {}\nhttp_headers = {{ \"Authorization\" = {} }}\n",
                toml_string(url),
                toml_string(&bearer)
            ),
            note: None,
        },
        AgentId::OpenCode => Snippet {
            file: "~/.config/opencode/opencode.json",
            body: pretty(json!({
                "mcp": { "servers": { "nexus": {
                    "type": "remote", "url": url, "oauth": false,
                    "headers": { "Authorization": bearer }
                }}}
            })),
            note: Some("\"oauth\": false is needed, or OpenCode tries to sign in to Nexus."),
        },
        AgentId::Cursor => Snippet {
            file: "~/.cursor/mcp.json",
            body: pretty(json!({
                "mcpServers": { "nexus": { "url": url, "headers": { "Authorization": bearer } } }
            })),
            note: Some("Cursor's header support is not confirmed yet."),
        },
        AgentId::GeminiCli => Snippet {
            file: "~/.gemini/settings.json",
            body: pretty(json!({
                "mcpServers": { "nexus": { "httpUrl": url, "headers": { "Authorization": bearer } } }
            })),
            note: None,
        },
    }
}

fn toml_string(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}
