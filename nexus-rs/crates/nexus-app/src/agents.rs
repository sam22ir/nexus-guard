//! The five coding agents Nexus knows: whether each looks installed, which audit-log names
//! count as that agent, and the exact configuration to connect it.
//!
//! Nothing here writes an agent's config: [`crate::connect`] does that. The snippets are the
//! same text, for the user to copy when Nexus cannot edit the file itself.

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
    /// which is what the audit log's `agent` field holds), matched loosely.
    ///
    /// Evidence (2026-12-19). Gemini CLI: the literal `gemini-cli-mcp-client` in its
    /// `packages/core/src/tools/mcp-client.ts` (read from the repository). OpenCode:
    /// `opencode`, from third-party write-ups of `packages/opencode/src/mcp/index.ts`; the
    /// repository file itself could not be fetched. Claude Code, Codex and Cursor: no
    /// primary source (Claude Code and Cursor are closed source, Codex's client-info name
    /// was not found), so those three fragments are GUESSES from the product names. Nothing
    /// was checked against a real agent talking to `nexus serve`; the first real call shows
    /// in Activity under whatever name it sends.
    fn audit_fragments(self) -> &'static [&'static str] {
        match self {
            AgentId::ClaudeCode => &["claude"],
            AgentId::Codex => &["codex"],
            AgentId::OpenCode => &["opencode"],
            AgentId::Cursor => &["cursor"],
            AgentId::GeminiCli => &["gemini"],
        }
    }

    /// The keys, outermost first, of the object in this agent's JSON settings that holds
    /// the MCP servers by name. Empty for Codex, whose file is TOML.
    pub fn json_servers_path(self) -> &'static [&'static str] {
        match self {
            AgentId::ClaudeCode | AgentId::Cursor | AgentId::GeminiCli => &["mcpServers"],
            // The layout of OpenCode's current docs, and of the repository's own
            // `opencode.json`. Older versions put the name directly under `mcp`.
            AgentId::OpenCode => &["mcp", "servers"],
            AgentId::Codex => &[],
        }
    }

    /// The key inside a server entry that holds its address.
    pub fn url_key(self) -> &'static str {
        match self {
            AgentId::GeminiCli => "httpUrl",
            _ => "url",
        }
    }

    /// The JSON entry for the `nexus` server: what is written to the file, and (wrapped in
    /// the keys above it) what the snippet shows. `bearer` is `Bearer <token>`.
    /// Not meaningful for Codex, which is TOML.
    pub fn json_entry(self, url: &str, bearer: &str) -> serde_json::Value {
        let headers = json!({ "Authorization": bearer });
        match self {
            AgentId::ClaudeCode => json!({ "type": "http", "url": url, "headers": headers }),
            AgentId::OpenCode => {
                json!({ "type": "remote", "url": url, "oauth": false, "headers": headers })
            }
            AgentId::Cursor => json!({ "url": url, "headers": headers }),
            AgentId::GeminiCli => json!({ "httpUrl": url, "headers": headers }),
            AgentId::Codex => json!({ "url": url, "http_headers": headers }),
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
    /// Whether Nexus is in this agent's settings. Filled in by the backend; [`detect`]
    /// leaves it [`Connection::unknown`].
    pub connection: Connection,
}

/// Where this agent's settings stand. Holds no token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    /// The settings file Nexus would edit, as text ("" when there is no home folder).
    pub file: String,
    pub state: ConnState,
    /// Projects with their own `nexus` entry (Claude Code), which override the global one.
    pub project_entries: usize,
    /// The folders whose own `.mcp.json` has one: folder paths only, never an address.
    pub project_folders: Vec<String>,
}

/// How many folders are named in text; the rest are counted.
const FOLDERS_SHOWN: usize = 3;

/// Plain words for "a project has its own `nexus` entry, which wins". Used by the Agents
/// card and by the notice after connecting. Names folders (never what is in their files).
pub fn overrides_text(count: usize, folders: &[String]) -> String {
    let (who, where_, them) = if count == 1 {
        ("1 project has its own", "that project", "it")
    } else {
        ("projects have their own", "those projects", "them")
    };
    let who = if count == 1 {
        who.to_string()
    } else {
        format!("{count} {who}")
    };
    let mut text = format!(
        "{who} nexus entry, and inside {where_} it takes priority over this one. Nexus never edits project files, so change or remove {them} yourself."
    );
    if !folders.is_empty() {
        let shown: Vec<&str> = folders
            .iter()
            .take(FOLDERS_SHOWN)
            .map(String::as_str)
            .collect();
        text.push_str(&format!(" In: {}", shown.join(", ")));
        if folders.len() > FOLDERS_SHOWN {
            text.push_str(&format!(" and {} more", folders.len() - FOLDERS_SHOWN));
        }
        text.push('.');
    }
    text
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnState {
    /// Not looked at yet, or the server has no address to compare with.
    Unknown,
    NotConnected,
    Connected,
    /// Nexus is there but the token or settings are out of date.
    NeedsUpdate,
    /// A server named `nexus` that points somewhere else (`what` is its address).
    Elsewhere {
        what: String,
    },
    /// The file cannot be edited by Nexus; the text says why.
    CannotEdit {
        why: String,
    },
}

impl Connection {
    pub fn unknown() -> Connection {
        Connection {
            file: String::new(),
            state: ConnState::Unknown,
            project_entries: 0,
            project_folders: Vec::new(),
        }
    }
}

/// Where to look. Injected so a test can use a temporary home folder and `PATH`.
#[derive(Debug, Clone, Default)]
pub struct AgentEnv {
    pub home: Option<PathBuf>,
    pub path_dirs: Vec<PathBuf>,
    /// Folders that hold desktop apps: `/Applications`, `%LOCALAPPDATA%\Programs`.
    pub app_dirs: Vec<PathBuf>,
    /// `CLAUDE_CONFIG_DIR`, which moves Claude Code's `.claude.json`. Honoured only when the
    /// panel itself was started with it set; whether Claude Code reads its user-level MCP
    /// servers from there is from memory, not from a doc.
    pub claude_config_dir: Option<PathBuf>,
    /// `CODEX_HOME`, which moves Codex's `config.toml` (not found in Codex's docs).
    pub codex_home: Option<PathBuf>,
    /// `XDG_CONFIG_HOME` (absolute values only), which moves OpenCode's folder.
    pub xdg_config_home: Option<PathBuf>,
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
        let absolute = |name: &str| var(name).filter(|p| p.is_absolute());
        AgentEnv {
            home,
            path_dirs,
            app_dirs,
            claude_config_dir: absolute("CLAUDE_CONFIG_DIR"),
            codex_home: absolute("CODEX_HOME"),
            xdg_config_home: absolute("XDG_CONFIG_HOME"),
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
                connection: Connection::unknown(),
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
    // The same entry the writer puts in the file, wrapped in the keys above it.
    let nested = |value: serde_json::Value, agent: AgentId| {
        let mut wrapped = json!({ "nexus": value });
        for key in agent.json_servers_path().iter().rev() {
            wrapped = json!({ *key: wrapped });
        }
        wrapped
    };
    match agent {
        AgentId::ClaudeCode => Snippet {
            file: "~/.claude.json (add to the top-level \"mcpServers\")",
            body: pretty(nested(agent.json_entry(url, &bearer), agent)),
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
            body: pretty(nested(agent.json_entry(url, &bearer), agent)),
            note: Some(
                "\"oauth\": false is needed, or OpenCode tries to sign in to Nexus. This is the layout of OpenCode's current docs (`mcp.servers`); older versions put the name directly under `mcp`.",
            ),
        },
        AgentId::Cursor => Snippet {
            file: "~/.cursor/mcp.json",
            body: pretty(nested(agent.json_entry(url, &bearer), agent)),
            note: Some(CURSOR_NOTE),
        },
        AgentId::GeminiCli => Snippet {
            file: "~/.gemini/settings.json",
            body: pretty(nested(agent.json_entry(url, &bearer), agent)),
            note: None,
        },
    }
}

/// Shown wherever Cursor is offered: the header config is from search snippets of Cursor's
/// docs and forum reports, not a page that could be read in full.
pub const CURSOR_NOTE: &str = "Cursor's support for a custom header is not confirmed: its docs could not be read in full and forum posts report headers being dropped. If Cursor does not show Nexus's tools, this is why.";

fn toml_string(value: &str) -> String {
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    format!("\"{escaped}\"")
}
