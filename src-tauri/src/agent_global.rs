//! User-level ("global") Nexus connections: one `nexus` entry in each agent's
//! own user config, so every registered project works without per-project setup.
//!
//! The entry carries no workspace. Nexus binds the project from the folder the
//! agent declares through MCP roots (see `mcp/nexus-server.mjs`), and refuses
//! any folder that is not inside a registered project. Only agents whose client
//! is confirmed to declare roots may use this path; everything else keeps the
//! per-project connect in `connect_agent_to_project`.
//!
//! Confirmed roots support: Claude Code (code.claude.com/docs/en/mcp, v2.1.203+).
//! Not confirmed: Codex, OpenCode. They are therefore not in GLOBAL_CAPABLE_AGENTS.
//! Their writers below are kept and tested so they can be enabled once confirmed.
//!
//! The home folder is a parameter, so tests run against a temp HOME and never
//! touch the real user files.
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;

use super::{backup_config_file, strip_codex_nexus_blocks, write_text_file_atomic};

/// Agents whose MCP client is confirmed to declare roots.
pub(crate) const GLOBAL_CAPABLE_AGENTS: &[&str] = &["claude"];

#[derive(Debug, Serialize)]
pub struct GlobalAgentEdit {
    /// Agent id: claude, codex or opencode.
    pub agent: String,
    /// The user-level config file this touches.
    pub path: String,
    /// add | update | unchanged | remove | not_present | per_project
    pub action: String,
    /// One plain sentence for the in-app dialog: what will change.
    pub summary: String,
    /// Backup copy written before the change ("" when nothing was written).
    pub backup: String,
}

fn is_global_capable(agent: &str) -> bool {
    GLOBAL_CAPABLE_AGENTS.contains(&agent)
}

fn user_config_path(home: &Path, agent: &str) -> Option<PathBuf> {
    match agent {
        "claude" => Some(home.join(".claude.json")),
        "codex" => Some(home.join(".codex").join("config.toml")),
        "opencode" => Some(home.join(".config").join("opencode").join("opencode.json")),
        _ => None,
    }
}

fn check_http_url(http_url: &str) -> Result<(), String> {
    if !http_url.starts_with("http://") && !http_url.starts_with("https://") {
        return Err("That Nexus URL is invalid. Use an http:// or https:// address.".to_string());
    }
    if http_url.contains("workspace=") {
        return Err("A user-level connection must not name a project. Connect this agent per project instead.".to_string());
    }
    Ok(())
}

fn json_object_error() -> String {
    "The agent config is damaged. Fix the file or delete it and try again.".to_string()
}

fn read_json_config(path: &Path) -> Result<serde_json::Value, String> {
    match fs::read_to_string(path) {
        Ok(raw) if raw.trim().is_empty() => Ok(serde_json::json!({})),
        Ok(raw) => serde_json::from_str(&raw).map_err(|_| json_object_error()),
        Err(_) => Ok(serde_json::json!({})),
    }
}

/// The map that holds the `nexus` key for this agent: Claude Code `mcpServers`,
/// OpenCode `mcp.servers` (the same shape the per-project connect writes).
fn json_nexus_slot<'a>(document: &'a mut serde_json::Value, agent: &str) -> Result<&'a mut serde_json::Map<String, serde_json::Value>, String> {
    let root = document.as_object_mut().ok_or_else(json_object_error)?;
    let holder = if agent == "opencode" {
        let mcp = root.entry("mcp").or_insert_with(|| serde_json::json!({}));
        mcp.as_object_mut().ok_or_else(json_object_error)?.entry("servers").or_insert_with(|| serde_json::json!({}))
    } else {
        root.entry("mcpServers").or_insert_with(|| serde_json::json!({}))
    };
    holder.as_object_mut().ok_or_else(json_object_error)
}

fn json_entry(agent: &str, http_url: &str) -> serde_json::Value {
    if agent == "opencode" {
        serde_json::json!({ "type": "remote", "url": http_url })
    } else {
        serde_json::json!({ "type": "http", "url": http_url })
    }
}

/// The `[mcp_servers.nexus]` table text, if the file has one.
fn codex_nexus_table(raw: &str) -> Option<&str> {
    let start = raw.find("[mcp_servers.nexus]")?;
    let rest = &raw[start + "[mcp_servers.nexus]".len()..];
    let end = rest.find("\n[").map(|index| index + 1).unwrap_or(rest.len());
    Some(&rest[..end])
}

fn codex_global_url_line(http_url: &str) -> String {
    format!("url = \"{http_url}\"")
}

/// Write (or update) the user-level Nexus entry for one agent. Idempotent:
/// an entry that already matches is left alone. Other entries are preserved.
/// `apply = false` only reports what would change.
pub(crate) fn write_global_entry(home: &Path, agent: &str, http_url: &str, apply: bool) -> Result<GlobalAgentEdit, String> {
    let path = user_config_path(home, agent).ok_or_else(|| "Unknown agent. Choose Codex, Claude Code, or OpenCode.".to_string())?;
    let existed = path.is_file();
    let (action, summary, next_text): (&str, String, Option<String>) = if agent == "codex" {
        let raw = fs::read_to_string(&path).unwrap_or_default();
        let line = codex_global_url_line(http_url);
        let current = codex_nexus_table(&raw);
        if current.map(|table| table.contains(&line)).unwrap_or(false) {
            ("unchanged", "Codex already has the user-level Nexus connection; nothing changes.".to_string(), None)
        } else {
            let mut output = strip_codex_nexus_blocks(&raw);
            if !output.is_empty() && !output.ends_with('\n') {
                output.push('\n');
            }
            output.push_str(&format!(
                "\n# Nexus Guard (user-level). Routes every project through Nexus; the project comes from the agent's folder.\n[mcp_servers.nexus]\n{line}\n"
            ));
            let action = if current.is_some() { "update" } else { "add" };
            let summary = if existed {
                format!("Add [mcp_servers.nexus] to {}. The file is backed up first.", path.display())
            } else {
                format!("Create {} with the user-level Nexus connection.", path.display())
            };
            (action, summary, Some(output))
        }
    } else {
        let mut document = read_json_config(&path)?;
        let desired = json_entry(agent, http_url);
        let slot = json_nexus_slot(&mut document, agent)?;
        if slot.get("nexus") == Some(&desired) {
            ("unchanged", format!("{} already has the user-level Nexus connection; nothing changes.", path.display()), None)
        } else {
            let action = if slot.contains_key("nexus") { "update" } else { "add" };
            slot.insert("nexus".to_string(), desired);
            let output = serde_json::to_string_pretty(&document).map_err(|_| json_object_error())? + "\n";
            let summary = if existed {
                format!("Add the Nexus entry to {} (other entries are kept). The file is backed up first.", path.display())
            } else {
                format!("Create {} with the user-level Nexus entry.", path.display())
            };
            (action, summary, Some(output))
        }
    };
    let mut backup = String::new();
    if apply {
        if let Some(text) = &next_text {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|_| "Nexus could not create the agent config folder. Check the folder is writable and try again.".to_string())?;
            }
            backup = backup_config_file(&path)?;
            write_text_file_atomic(&path, text)?;
        }
    }
    Ok(GlobalAgentEdit { agent: agent.to_string(), path: path.to_string_lossy().into_owned(), action: action.to_string(), summary, backup })
}

/// Remove only a user-level Nexus entry (one that names no project). Entries
/// bound to a project are left alone, as are all other servers.
pub(crate) fn remove_global_entry(home: &Path, agent: &str, apply: bool) -> Result<GlobalAgentEdit, String> {
    let path = user_config_path(home, agent).ok_or_else(|| "Unknown agent. Choose Codex, Claude Code, or OpenCode.".to_string())?;
    let none = |summary: String| GlobalAgentEdit { agent: agent.to_string(), path: path.to_string_lossy().into_owned(), action: "not_present".to_string(), summary, backup: String::new() };
    if !path.is_file() {
        return Ok(none("No user-level Nexus connection to remove.".to_string()));
    }
    let (next_text, present) = if agent == "codex" {
        let raw = fs::read_to_string(&path).map_err(|_| "Nexus could not read the agent config.".to_string())?;
        let global = codex_nexus_table(&raw).map(|table| table.contains("url =") && !table.contains("workspace=")).unwrap_or(false);
        if !global {
            return Ok(none("No user-level Nexus connection to remove.".to_string()));
        }
        (strip_codex_nexus_blocks(&raw), true)
    } else {
        let mut document = read_json_config(&path)?;
        let slot = json_nexus_slot(&mut document, agent)?;
        let global = slot.get("nexus").and_then(|entry| entry.get("url")).and_then(|url| url.as_str()).map(|url| !url.contains("workspace=")).unwrap_or(false);
        if !global {
            return Ok(none("No user-level Nexus connection to remove.".to_string()));
        }
        slot.remove("nexus");
        (serde_json::to_string_pretty(&document).map_err(|_| json_object_error())? + "\n", true)
    };
    let mut backup = String::new();
    if apply && present {
        backup = backup_config_file(&path)?;
        write_text_file_atomic(&path, &next_text)?;
    }
    Ok(GlobalAgentEdit {
        agent: agent.to_string(),
        path: path.to_string_lossy().into_owned(),
        action: "remove".to_string(),
        summary: format!("Remove the user-level Nexus entry from {}. Other entries are kept. The file is backed up first.", path.display()),
        backup,
    })
}

/// Gate: only confirmed global-capable agents. Other agents get a per-project plan.
fn connect_global_in(home: &Path, agent: &str, http_url: &str, apply: bool) -> Result<GlobalAgentEdit, String> {
    check_http_url(http_url)?;
    if !is_global_capable(agent) {
        return Ok(GlobalAgentEdit {
            agent: agent.to_string(),
            path: String::new(),
            action: "per_project".to_string(),
            summary: "This agent does not share its project folder with Nexus, so it stays per project: connect it in each project.".to_string(),
            backup: String::new(),
        });
    }
    write_global_entry(home, agent, http_url, apply)
}

fn home_or_error() -> Result<PathBuf, String> {
    super::home_dir().ok_or_else(|| "Nexus could not find your home folder.".to_string())
}

#[tauri::command]
pub fn plan_agent_global(agent: String, http_url: Option<String>) -> Result<GlobalAgentEdit, String> {
    let url = http_url.unwrap_or_else(super::default_nexus_http_url);
    connect_global_in(&home_or_error()?, agent.trim(), url.trim(), false)
}

#[tauri::command]
pub fn connect_agent_globally(agent: String, http_url: Option<String>) -> Result<GlobalAgentEdit, String> {
    let url = http_url.unwrap_or_else(super::default_nexus_http_url);
    connect_global_in(&home_or_error()?, agent.trim(), url.trim(), true)
}

#[tauri::command]
pub fn disconnect_agent_globally(agent: String) -> Result<GlobalAgentEdit, String> {
    remove_global_entry(&home_or_error()?, agent.trim(), true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    const URL: &str = "http://127.0.0.1:39102/mcp";

    fn temp_home(tag: &str) -> PathBuf {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("nexus-global-{tag}-{stamp}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn claude_global_add_is_idempotent_and_keeps_other_entries() {
        let home = temp_home("claude-add");
        fs::write(
            home.join(".claude.json"),
            r#"{"numStartups":3,"mcpServers":{"github":{"type":"stdio","command":"gh-mcp"}}}"#,
        )
        .unwrap();
        let first = connect_global_in(&home, "claude", URL, true).unwrap();
        assert_eq!(first.action, "add");
        assert!(!first.backup.is_empty(), "existing file is backed up");
        assert!(Path::new(&first.backup).is_file());
        let doc: serde_json::Value = serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
        assert_eq!(doc["numStartups"], 3, "unrelated keys survive");
        assert_eq!(doc["mcpServers"]["github"]["command"], "gh-mcp", "other servers survive");
        assert_eq!(doc["mcpServers"]["nexus"]["url"], URL);
        assert!(doc["mcpServers"]["nexus"]["url"].as_str().unwrap().find("workspace=").is_none());
        let second = connect_global_in(&home, "claude", URL, true).unwrap();
        assert_eq!(second.action, "unchanged");
        assert!(second.backup.is_empty(), "no second backup when nothing changes");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn claude_global_replaces_a_project_bound_entry_and_remove_only_takes_global() {
        let home = temp_home("claude-bound");
        fs::write(
            home.join(".claude.json"),
            r#"{"mcpServers":{"nexus":{"type":"http","url":"http://127.0.0.1:39102/mcp?workspace=%2Ftmp%2Fapp"}}}"#,
        )
        .unwrap();
        // A project-bound entry is not a global one, so removing a global connection leaves it.
        let none = remove_global_entry(&home, "claude", true).unwrap();
        assert_eq!(none.action, "not_present");
        let doc: serde_json::Value = serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
        assert!(doc["mcpServers"]["nexus"]["url"].as_str().unwrap().contains("workspace="));
        // Connecting globally replaces it with the workspace-free entry.
        let edit = connect_global_in(&home, "claude", URL, true).unwrap();
        assert_eq!(edit.action, "update");
        let doc: serde_json::Value = serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
        assert_eq!(doc["mcpServers"]["nexus"]["url"], URL);
        let removed = remove_global_entry(&home, "claude", true).unwrap();
        assert_eq!(removed.action, "remove");
        let doc: serde_json::Value = serde_json::from_str(&fs::read_to_string(home.join(".claude.json")).unwrap()).unwrap();
        assert!(doc["mcpServers"].get("nexus").is_none());
        let again = remove_global_entry(&home, "claude", true).unwrap();
        assert_eq!(again.action, "not_present");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn dry_run_writes_nothing() {
        let home = temp_home("dry");
        let plan = connect_global_in(&home, "claude", URL, false).unwrap();
        assert_eq!(plan.action, "add");
        assert!(!home.join(".claude.json").exists());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn agents_without_confirmed_roots_stay_per_project() {
        let home = temp_home("gate");
        for agent in ["codex", "opencode"] {
            let plan = connect_global_in(&home, agent, URL, true).unwrap();
            assert_eq!(plan.action, "per_project", "{agent}");
        }
        assert!(!home.join(".codex").exists());
        assert!(!home.join(".config").exists());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn codex_writer_is_idempotent_and_keeps_other_servers() {
        let home = temp_home("codex-writer");
        fs::create_dir_all(home.join(".codex")).unwrap();
        fs::write(
            home.join(".codex").join("config.toml"),
            "model = \"gpt\"\n\n[mcp_servers.docs]\ncommand = \"docs-mcp\"\n",
        )
        .unwrap();
        let first = write_global_entry(&home, "codex", URL, true).unwrap();
        assert_eq!(first.action, "add");
        let text = fs::read_to_string(home.join(".codex").join("config.toml")).unwrap();
        assert!(text.contains("model = \"gpt\""));
        assert!(text.contains("[mcp_servers.docs]"));
        assert!(text.contains(&format!("url = \"{URL}\"")));
        let second = write_global_entry(&home, "codex", URL, true).unwrap();
        assert_eq!(second.action, "unchanged");
        assert_eq!(fs::read_to_string(home.join(".codex").join("config.toml")).unwrap(), text);
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn opencode_writer_keeps_other_servers_and_is_idempotent() {
        let home = temp_home("opencode-writer");
        let dir = home.join(".config").join("opencode");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("opencode.json"), r#"{"theme":"dark","mcp":{"servers":{"docs":{"type":"local"}}}}"#).unwrap();
        let first = write_global_entry(&home, "opencode", URL, true).unwrap();
        assert_eq!(first.action, "add");
        let doc: serde_json::Value = serde_json::from_str(&fs::read_to_string(dir.join("opencode.json")).unwrap()).unwrap();
        assert_eq!(doc["theme"], "dark");
        assert_eq!(doc["mcp"]["servers"]["docs"]["type"], "local");
        assert_eq!(doc["mcp"]["servers"]["nexus"]["url"], URL);
        assert_eq!(write_global_entry(&home, "opencode", URL, true).unwrap().action, "unchanged");
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn rejects_project_bound_or_non_http_urls() {
        let home = temp_home("badurl");
        assert!(connect_global_in(&home, "claude", "http://127.0.0.1:39102/mcp?workspace=%2Fx", false).is_err());
        assert!(connect_global_in(&home, "claude", "ftp://127.0.0.1/mcp", false).is_err());
        let _ = fs::remove_dir_all(&home);
    }

    #[test]
    fn damaged_claude_config_is_left_untouched() {
        let home = temp_home("damaged");
        fs::write(home.join(".claude.json"), "{ not json").unwrap();
        assert!(connect_global_in(&home, "claude", URL, true).is_err());
        assert_eq!(fs::read_to_string(home.join(".claude.json")).unwrap(), "{ not json");
        let _ = fs::remove_dir_all(&home);
    }
}
