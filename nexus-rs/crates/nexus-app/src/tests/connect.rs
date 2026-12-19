//! The agent settings writers, against a temporary home folder. Nothing here touches the
//! real home: every path comes from the `AgentEnv`, and `guard` panics on a write outside
//! the temp folder.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use tempfile::TempDir;

use crate::agents::{AgentEnv, AgentId};
use crate::connect::{
    Action, ConnectError, EntryState, Replace, Target, config_file, connect, disconnect, inspect,
    origin_of,
};

const URL: &str = "http://127.0.0.1:24680/mcp";
const TOKEN: &str = "tok-NEW-0123456789abcdef";
const OLD_SECRET: &str = "OLDSECRET-9f8e7d6c";

struct Home {
    _dir: TempDir,
    env: AgentEnv,
    root: PathBuf,
}

fn home() -> Home {
    let dir = TempDir::new().unwrap();
    let root = dir.path().join("home");
    fs::create_dir_all(&root).unwrap();
    let env = AgentEnv {
        home: Some(root.clone()),
        ..AgentEnv::default()
    };
    Home {
        _dir: dir,
        env,
        root,
    }
}

fn target(token: &str) -> Target<'_> {
    Target {
        url: URL,
        token,
        now: 1_800_000_000,
    }
}

fn file(h: &Home, agent: AgentId) -> PathBuf {
    config_file(agent, &h.env).unwrap()
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

fn json_of(path: &Path) -> Value {
    serde_json::from_str(&read(path)).unwrap()
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn backups(path: &Path) -> Vec<PathBuf> {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let mut found: Vec<PathBuf> = fs::read_dir(path.parent().unwrap())
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| {
            p.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&format!("{name}.nexus-backup-"))
        })
        .collect();
    found.sort();
    found
}

#[cfg(unix)]
fn mode(path: &Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path).unwrap().permissions().mode() & 0o777
}

const JSON_AGENTS: [AgentId; 4] = [
    AgentId::ClaudeCode,
    AgentId::OpenCode,
    AgentId::Cursor,
    AgentId::GeminiCli,
];

fn entry_of(agent: AgentId, root: &Value) -> Value {
    let mut node = root;
    for key in agent.json_servers_path() {
        node = &node[*key];
    }
    node["nexus"].clone()
}

#[test]
fn each_agent_gets_its_own_shape_in_its_own_file() {
    let h = home();
    let expected: [(AgentId, &str, Value); 4] = [
        (
            AgentId::ClaudeCode,
            ".claude.json",
            json!({"type":"http","url":URL,"headers":{"Authorization":format!("Bearer {TOKEN}")}}),
        ),
        (
            AgentId::OpenCode,
            ".config/opencode/opencode.json",
            json!({"type":"remote","url":URL,"oauth":false,"headers":{"Authorization":format!("Bearer {TOKEN}")}}),
        ),
        (
            AgentId::Cursor,
            ".cursor/mcp.json",
            json!({"url":URL,"headers":{"Authorization":format!("Bearer {TOKEN}")}}),
        ),
        (
            AgentId::GeminiCli,
            ".gemini/settings.json",
            json!({"httpUrl":URL,"headers":{"Authorization":format!("Bearer {TOKEN}")}}),
        ),
    ];
    for (agent, relative, entry) in expected {
        let change = connect(agent, &h.env, target(TOKEN), Replace::No).unwrap();
        assert_eq!(change.action, Action::Added, "{agent:?}");
        assert_eq!(change.backup, None, "a new file has nothing to back up");
        let path = h.root.join(relative);
        assert_eq!(change.file, path);
        assert_eq!(entry_of(agent, &json_of(&path)), entry, "{agent:?}");
    }
    let change = connect(AgentId::Codex, &h.env, target(TOKEN), Replace::No).unwrap();
    assert_eq!(change.action, Action::Added);
    let toml = read(&h.root.join(".codex/config.toml"));
    assert!(toml.contains("[mcp_servers.nexus]"), "{toml}");
    assert!(toml.contains(&format!("url = \"{URL}\"")), "{toml}");
    assert!(
        toml.contains(&format!(
            "http_headers = {{ Authorization = \"Bearer {TOKEN}\" }}"
        )),
        "{toml}"
    );
}

#[cfg(unix)]
#[test]
fn a_written_file_holds_a_token_so_it_is_0600_even_if_it_was_not_before() {
    use std::os::unix::fs::PermissionsExt;
    let h = home();
    for agent in AgentId::ALL {
        let path = file(&h, agent);
        write(&path, if agent == AgentId::Codex { "" } else { "{}" });
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        connect(agent, &h.env, target(TOKEN), Replace::No).unwrap();
        assert_eq!(mode(&path), 0o600, "{agent:?}");
        for backup in backups(&path) {
            assert_eq!(mode(&backup), 0o600, "backups are private too");
        }
    }
}

#[test]
fn only_the_nexus_entry_changes_and_the_order_and_indent_are_kept() {
    let h = home();
    let path = file(&h, AgentId::ClaudeCode);
    let before = "{\n    \"zeta\": 1,\n    \"mcpServers\": {\n        \"godot\": { \"type\": \"stdio\", \"command\": \"x\" }\n    },\n    \"alpha\": [1, 2]\n}\n";
    write(&path, before);
    let change = connect(AgentId::ClaudeCode, &h.env, target(TOKEN), Replace::No).unwrap();
    assert_eq!(change.action, Action::Added);

    let after = read(&path);
    let order: Vec<usize> = ["\"zeta\"", "\"mcpServers\"", "\"alpha\""]
        .iter()
        .map(|k| after.find(k).unwrap())
        .collect();
    assert!(
        order.windows(2).all(|w| w[0] < w[1]),
        "keys keep their order: {after}"
    );
    assert!(
        after.contains("\n    \"zeta\""),
        "4-space indent kept: {after}"
    );
    assert!(after.ends_with("}\n"), "trailing newline kept");
    let value: Value = serde_json::from_str(&after).unwrap();
    assert_eq!(value["alpha"], json!([1, 2]));
    assert_eq!(value["mcpServers"]["godot"]["command"], "x");
    assert!(value["mcpServers"]["nexus"].is_object());

    let backup = change.backup.expect("an existing file is backed up first");
    assert_eq!(read(&backup), before, "the backup is the old bytes");
}

#[test]
fn a_file_without_a_trailing_newline_stays_without_one() {
    let h = home();
    let path = file(&h, AgentId::Cursor);
    write(&path, "{\"mcpServers\":{}}");
    connect(AgentId::Cursor, &h.env, target(TOKEN), Replace::No).unwrap();
    assert!(!read(&path).ends_with('\n'));
}

#[test]
fn running_connect_twice_changes_nothing_the_second_time() {
    let h = home();
    for agent in AgentId::ALL {
        let path = file(&h, agent);
        write(
            &path,
            if agent == AgentId::Codex {
                "# mine\n"
            } else {
                "{\"a\":1}"
            },
        );
        let first = connect(agent, &h.env, target(TOKEN), Replace::No).unwrap();
        assert_eq!(first.action, Action::Added);
        let bytes = fs::read(&path).unwrap();
        let backups_before = backups(&path);
        let second = connect(agent, &h.env, target(TOKEN), Replace::No).unwrap();
        assert_eq!(second.action, Action::Unchanged, "{agent:?}");
        assert_eq!(second.backup, None);
        assert_eq!(fs::read(&path).unwrap(), bytes, "{agent:?}: not rewritten");
        assert_eq!(backups(&path), backups_before, "{agent:?}: no new backup");
    }
}

#[test]
fn an_old_nexus_entry_is_replaced_only_after_a_yes_and_never_echoed() {
    let h = home();
    let path = file(&h, AgentId::ClaudeCode);
    // The old Node server: a query-string token on port 3939.
    let old_url = format!("http://127.0.0.1:3939/mcp?key={OLD_SECRET}");
    let before = serde_json::to_string_pretty(&json!({
        "mcpServers": { "nexus": { "type": "http", "url": old_url }, "keep": { "command": "k" } }
    }))
    .unwrap();
    write(&path, &before);

    let refused = connect(AgentId::ClaudeCode, &h.env, target(TOKEN), Replace::No).unwrap_err();
    assert_eq!(
        refused,
        ConnectError::NeedsReplace {
            what: "http://127.0.0.1:3939".to_string()
        }
    );
    assert!(
        !format!("{refused} {refused:?}").contains(OLD_SECRET),
        "the old token is never shown"
    );
    assert_eq!(read(&path), before, "nothing was written without a yes");
    assert!(backups(&path).is_empty());

    let seen = inspect(AgentId::ClaudeCode, &h.env, Some(target(TOKEN))).unwrap();
    assert_eq!(
        seen.state,
        EntryState::Other {
            what: "http://127.0.0.1:3939".to_string()
        }
    );

    let change = connect(AgentId::ClaudeCode, &h.env, target(TOKEN), Replace::Yes).unwrap();
    assert_eq!(change.action, Action::Replaced);
    let after = json_of(&path);
    assert_eq!(after["mcpServers"]["nexus"]["url"], URL);
    assert!(after["mcpServers"]["nexus"].get("headers").is_some());
    assert!(
        !read(&path).contains(OLD_SECRET),
        "the old entry is gone from the file"
    );
    assert_eq!(
        after["mcpServers"]["keep"]["command"], "k",
        "other servers stay"
    );
    let backup = change.backup.unwrap();
    assert_eq!(
        read(&backup),
        before,
        "the old entry is recoverable from the backup"
    );
    #[cfg(unix)]
    assert_eq!(
        mode(&backup),
        0o600,
        "the backup holds the old token, so it is private"
    );
    assert_eq!(
        inspect(AgentId::ClaudeCode, &h.env, Some(target(TOKEN)))
            .unwrap()
            .state,
        EntryState::Current
    );
}

#[test]
fn a_stdio_entry_named_nexus_is_described_without_a_command_line() {
    let h = home();
    write(
        &file(&h, AgentId::Cursor),
        &json!({"mcpServers":{"nexus":{"command":"node","args":["/x/mcp.js","--token",OLD_SECRET]}}})
            .to_string(),
    );
    let err = connect(AgentId::Cursor, &h.env, target(TOKEN), Replace::No).unwrap_err();
    assert!(matches!(err, ConnectError::NeedsReplace { .. }));
    assert!(!err.to_string().contains(OLD_SECRET));
    assert!(!err.to_string().contains("/x/mcp.js"));
}

#[test]
fn a_changed_token_updates_the_entry_and_keeps_what_the_user_added() {
    let h = home();
    let path = file(&h, AgentId::ClaudeCode);
    connect(
        AgentId::ClaudeCode,
        &h.env,
        target("old-token-aaaaaaaa"),
        Replace::No,
    )
    .unwrap();
    let mut value = json_of(&path);
    value["mcpServers"]["nexus"]["timeout"] = json!(5);
    value["mcpServers"]["nexus"]["headers"]["X-Extra"] = json!("1");
    fs::write(&path, serde_json::to_string_pretty(&value).unwrap()).unwrap();

    assert_eq!(
        inspect(AgentId::ClaudeCode, &h.env, Some(target(TOKEN)))
            .unwrap()
            .state,
        EntryState::Outdated
    );
    let change = connect(AgentId::ClaudeCode, &h.env, target(TOKEN), Replace::No).unwrap();
    assert_eq!(change.action, Action::Updated);
    let entry = entry_of(AgentId::ClaudeCode, &json_of(&path));
    assert_eq!(entry["headers"]["Authorization"], format!("Bearer {TOKEN}"));
    assert_eq!(entry["headers"]["X-Extra"], "1");
    assert_eq!(entry["timeout"], 5);
    assert!(!read(&path).contains("old-token-aaaaaaaa"));
    assert!(change.backup.is_some());
}

#[test]
fn disconnect_removes_only_the_nexus_entry_and_backs_up_first() {
    let h = home();
    for agent in JSON_AGENTS {
        let path = file(&h, agent);
        let mut root = json!({"keepme": true});
        let mut node = &mut root;
        for key in agent.json_servers_path() {
            node[*key] = json!({});
            node = &mut node[*key];
        }
        node["other"] = json!({"url": "https://example.com/mcp"});
        write(&path, &serde_json::to_string_pretty(&root).unwrap());
        connect(agent, &h.env, target(TOKEN), Replace::No).unwrap();
        let connected = read(&path);

        let change = disconnect(agent, &h.env, target(TOKEN)).unwrap();
        assert_eq!(change.action, Action::Removed, "{agent:?}");
        let after = json_of(&path);
        assert_eq!(after["keepme"], true);
        assert!(
            entry_of_opt(agent, &after).is_none(),
            "{agent:?}: nexus is gone"
        );
        assert_eq!(
            read_servers(agent, &after)["other"]["url"],
            "https://example.com/mcp"
        );
        assert_eq!(read(&change.backup.unwrap()), connected);

        let again = disconnect(agent, &h.env, target(TOKEN)).unwrap();
        assert_eq!(again.action, Action::Unchanged, "{agent:?}");
    }
}

fn read_servers(agent: AgentId, root: &Value) -> Value {
    let mut node = root;
    for key in agent.json_servers_path() {
        node = &node[*key];
    }
    node.clone()
}

fn entry_of_opt(agent: AgentId, root: &Value) -> Option<Value> {
    read_servers(agent, root).get("nexus").cloned()
}

#[test]
fn disconnect_leaves_an_entry_that_points_elsewhere() {
    let h = home();
    let path = file(&h, AgentId::ClaudeCode);
    let before = json!({"mcpServers":{"nexus":{"type":"http","url":"http://127.0.0.1:3939/mcp"}}})
        .to_string();
    write(&path, &before);
    let err = disconnect(AgentId::ClaudeCode, &h.env, target(TOKEN)).unwrap_err();
    assert_eq!(
        err,
        ConnectError::NotOurs {
            what: "http://127.0.0.1:3939".to_string()
        }
    );
    assert_eq!(read(&path), before);
    assert!(backups(&path).is_empty());
}

#[test]
fn a_file_that_is_not_plain_json_is_left_alone_with_fixed_wording() {
    let h = home();
    for agent in JSON_AGENTS {
        let path = file(&h, agent);
        // Comments (OpenCode's .jsonc style) with a secret on a commented line.
        let before = format!("{{\n  // token {OLD_SECRET}\n  \"a\": 1\n}}\n");
        write(&path, &before);
        let err = connect(agent, &h.env, target(TOKEN), Replace::Yes).unwrap_err();
        assert!(matches!(err, ConnectError::Unsupported(_)), "{agent:?}");
        assert!(!err.to_string().contains(OLD_SECRET), "{err}");
        assert_eq!(read(&path), before, "{agent:?}: untouched");
        assert!(backups(&path).is_empty());
        assert!(matches!(
            inspect(agent, &h.env, Some(target(TOKEN))),
            Err(ConnectError::Unsupported(_))
        ));
    }
}

#[test]
fn a_servers_key_that_is_not_an_object_is_refused_not_overwritten() {
    let h = home();
    let path = file(&h, AgentId::ClaudeCode);
    let before = "{\"mcpServers\": [1, 2]}";
    write(&path, before);
    assert!(matches!(
        connect(AgentId::ClaudeCode, &h.env, target(TOKEN), Replace::Yes),
        Err(ConnectError::Unsupported(_))
    ));
    assert_eq!(read(&path), before);
}

#[test]
fn a_bom_and_an_empty_file_are_both_fine() {
    let h = home();
    let path = file(&h, AgentId::GeminiCli);
    write(&path, "\u{feff}{\"theme\":\"dark\"}");
    connect(AgentId::GeminiCli, &h.env, target(TOKEN), Replace::No).unwrap();
    assert_eq!(json_of(&path)["theme"], "dark");
    let empty = file(&h, AgentId::Cursor);
    write(&empty, "  \n");
    connect(AgentId::Cursor, &h.env, target(TOKEN), Replace::No).unwrap();
    assert!(json_of(&empty)["mcpServers"]["nexus"].is_object());
}

#[cfg(unix)]
#[test]
fn a_symlinked_settings_file_is_written_through_the_link() {
    let h = home();
    let real = h.root.join("dotfiles").join("claude.json");
    write(&real, "{\"mine\":true}");
    let link = h.root.join(".claude.json");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let change = connect(AgentId::ClaudeCode, &h.env, target(TOKEN), Replace::No).unwrap();
    assert!(
        fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink(),
        "the link is still a link"
    );
    assert_eq!(change.file, link);
    let value = json_of(&real);
    assert_eq!(value["mine"], true);
    assert!(value["mcpServers"]["nexus"].is_object());
    assert_eq!(
        backups(&real).len(),
        1,
        "the backup sits beside the real file"
    );

    let dangling = h.root.join(".cursor").join("mcp.json");
    fs::create_dir_all(dangling.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(h.root.join("nowhere.json"), &dangling).unwrap();
    assert!(matches!(
        connect(AgentId::Cursor, &h.env, target(TOKEN), Replace::No),
        Err(ConnectError::Unsupported(_))
    ));
}

#[test]
fn claude_code_project_entries_are_counted_and_never_edited() {
    let h = home();
    let path = file(&h, AgentId::ClaudeCode);
    let before = serde_json::to_string_pretty(&json!({
        "projects": {
            "/work/a": { "mcpServers": { "nexus": { "type": "http", "url": "http://127.0.0.1:3939/mcp" } } },
            "/work/b": { "mcpServers": { "other": {} } },
            "/work/c": { "mcpServers": { "nexus": { "command": "old" } } }
        }
    }))
    .unwrap();
    write(&path, &before);
    let seen = inspect(AgentId::ClaudeCode, &h.env, Some(target(TOKEN))).unwrap();
    assert_eq!(seen.project_entries, 2);
    assert_eq!(seen.state, EntryState::Absent, "user level has none");
    let change = connect(AgentId::ClaudeCode, &h.env, target(TOKEN), Replace::No).unwrap();
    assert_eq!(change.project_entries, 2);
    let after = json_of(&path);
    assert_eq!(
        after["projects"],
        serde_json::from_str::<Value>(&before).unwrap()["projects"]
    );
    assert_eq!(
        inspect(AgentId::Cursor, &h.env, None)
            .unwrap()
            .project_entries,
        0
    );
}

#[test]
fn opencode_follows_xdg_and_jsonc_and_refuses_the_older_layout() {
    let h = home();
    // XDG_CONFIG_HOME moves the folder.
    let xdg = h.root.join("xdgcfg");
    let env = AgentEnv {
        xdg_config_home: Some(xdg.clone()),
        ..h.env.clone()
    };
    assert_eq!(
        config_file(AgentId::OpenCode, &env).unwrap(),
        xdg.join("opencode").join("opencode.json")
    );
    // A lone opencode.jsonc is the file OpenCode reads.
    let jsonc = h.root.join(".config/opencode/opencode.jsonc");
    write(&jsonc, "{\"theme\":\"x\"}");
    assert_eq!(config_file(AgentId::OpenCode, &h.env).unwrap(), jsonc);
    connect(AgentId::OpenCode, &h.env, target(TOKEN), Replace::No).unwrap();
    assert!(json_of(&jsonc)["mcp"]["servers"]["nexus"].is_object());
    // Once opencode.json exists it wins.
    let plain = h.root.join(".config/opencode/opencode.json");
    write(&plain, "{}");
    assert_eq!(config_file(AgentId::OpenCode, &h.env).unwrap(), plain);

    // The older layout (names directly under "mcp") is not guessed at.
    fs::remove_file(&plain).unwrap();
    fs::remove_file(&jsonc).unwrap();
    let before =
        json!({"mcp": {"notion": {"type": "remote", "url": "https://mcp.notion.com/mcp"}}})
            .to_string();
    write(&plain, &before);
    assert!(matches!(
        connect(AgentId::OpenCode, &h.env, target(TOKEN), Replace::Yes),
        Err(ConnectError::Unsupported(_))
    ));
    assert_eq!(read(&plain), before);
}

#[test]
fn claude_code_and_codex_follow_their_own_folder_variables() {
    let h = home();
    let env = AgentEnv {
        claude_config_dir: Some(h.root.join("cc")),
        codex_home: Some(h.root.join("cx")),
        ..h.env.clone()
    };
    assert_eq!(
        config_file(AgentId::ClaudeCode, &env).unwrap(),
        h.root.join("cc").join(".claude.json")
    );
    assert_eq!(
        config_file(AgentId::Codex, &env).unwrap(),
        h.root.join("cx").join("config.toml")
    );
}

#[test]
fn without_a_home_folder_nothing_is_written() {
    let env = AgentEnv::default();
    assert_eq!(
        connect(AgentId::ClaudeCode, &env, target(TOKEN), Replace::No),
        Err(ConnectError::NoHome)
    );
    assert_eq!(config_file(AgentId::Cursor, &env), None);
}

// ---- Codex (TOML) ----------------------------------------------------------------------

#[test]
fn codex_keeps_comments_other_servers_and_unknown_keys() {
    let h = home();
    let path = file(&h, AgentId::Codex);
    let before = "# my codex setup\nmodel = \"gpt-x\"   # keep this\n\n[mcp_servers.figma]\nurl = \"https://mcp.figma.com/mcp\"\n\n[profiles.fast]\nmodel = \"small\"\n";
    write(&path, before);
    let change = connect(AgentId::Codex, &h.env, target(TOKEN), Replace::No).unwrap();
    assert_eq!(change.action, Action::Added);
    let after = read(&path);
    // The new table sits with the other mcp_servers; take it out and the file is the old
    // one, byte for byte (comments, spacing and other tables included).
    let block = format!(
        "[mcp_servers.nexus]\nurl = \"{URL}\"\nhttp_headers = {{ Authorization = \"Bearer {TOKEN}\" }}\n\n"
    );
    assert!(after.contains(&block), "{after}");
    assert_eq!(after.replace(&block, ""), before);
    assert!(after.contains("[mcp_servers.nexus]"));
    assert_eq!(read(&change.backup.unwrap()), before);

    // Idempotent.
    assert_eq!(
        connect(AgentId::Codex, &h.env, target(TOKEN), Replace::No)
            .unwrap()
            .action,
        Action::Unchanged
    );
    assert_eq!(read(&path), after);
}

#[test]
fn codex_updates_its_own_entry_in_place_and_replaces_a_foreign_one_after_a_yes() {
    let h = home();
    let path = file(&h, AgentId::Codex);
    write(
        &path,
        "[mcp_servers.nexus]\nurl = \"http://127.0.0.1:24680/mcp\"\nstartup_timeout_sec = 30\nhttp_headers = { \"Authorization\" = \"Bearer stale-token-123\", \"X-Mine\" = \"1\" }\n",
    );
    let seen = inspect(AgentId::Codex, &h.env, Some(target(TOKEN))).unwrap();
    assert_eq!(seen.state, EntryState::Outdated);
    let change = connect(AgentId::Codex, &h.env, target(TOKEN), Replace::No).unwrap();
    assert_eq!(change.action, Action::Updated);
    let after = read(&path);
    assert!(after.contains("startup_timeout_sec = 30"), "{after}");
    assert!(after.contains("X-Mine"), "{after}");
    assert!(
        after.contains(TOKEN) && !after.contains("stale-token-123"),
        "{after}"
    );

    // A foreign entry needs a yes.
    write(
        &path,
        &format!("[mcp_servers.nexus]\nurl = \"http://127.0.0.1:3939/mcp?key={OLD_SECRET}\"\n"),
    );
    let err = connect(AgentId::Codex, &h.env, target(TOKEN), Replace::No).unwrap_err();
    assert_eq!(
        err,
        ConnectError::NeedsReplace {
            what: "http://127.0.0.1:3939".to_string()
        }
    );
    assert!(!err.to_string().contains(OLD_SECRET));
    let change = connect(AgentId::Codex, &h.env, target(TOKEN), Replace::Yes).unwrap();
    assert_eq!(change.action, Action::Replaced);
    assert!(!read(&path).contains(OLD_SECRET));
    assert!(read(&change.backup.unwrap()).contains(OLD_SECRET));
}

#[test]
fn codex_disconnect_removes_only_nexus() {
    let h = home();
    let path = file(&h, AgentId::Codex);
    write(&path, "[mcp_servers.figma]\nurl = \"https://x/mcp\"\n");
    connect(AgentId::Codex, &h.env, target(TOKEN), Replace::No).unwrap();
    let change = disconnect(AgentId::Codex, &h.env, target(TOKEN)).unwrap();
    assert_eq!(change.action, Action::Removed);
    let after = read(&path);
    assert!(after.contains("[mcp_servers.figma]"));
    assert!(!after.contains("nexus"), "{after}");
    assert_eq!(
        disconnect(AgentId::Codex, &h.env, target(TOKEN))
            .unwrap()
            .action,
        Action::Unchanged
    );
}

#[test]
fn broken_toml_is_refused_and_its_text_never_quoted() {
    let h = home();
    let path = file(&h, AgentId::Codex);
    let before = format!("token = \"{OLD_SECRET}\n[broken\n");
    write(&path, &before);
    let err = connect(AgentId::Codex, &h.env, target(TOKEN), Replace::Yes).unwrap_err();
    assert!(matches!(err, ConnectError::Unsupported(_)));
    assert!(!format!("{err} {err:?}").contains(OLD_SECRET));
    assert_eq!(read(&path), before);
    let odd = "mcp_servers = 5\n";
    write(&path, odd);
    assert!(matches!(
        connect(AgentId::Codex, &h.env, target(TOKEN), Replace::Yes),
        Err(ConnectError::Unsupported(_))
    ));
    assert_eq!(read(&path), odd);
}

// ---- no secret leaks -------------------------------------------------------------------

#[test]
fn a_change_report_and_every_error_carry_no_token() {
    let h = home();
    let change = connect(AgentId::ClaudeCode, &h.env, target(TOKEN), Replace::No).unwrap();
    assert!(!format!("{change:?}").contains(TOKEN));
    for err in [
        ConnectError::NoHome,
        ConnectError::Io("permission denied".to_string()),
        ConnectError::Unsupported("x".to_string()),
    ] {
        assert!(!format!("{err} {err:?}").contains(TOKEN));
    }
}

#[test]
fn origin_of_cuts_everything_but_scheme_and_host() {
    assert_eq!(
        origin_of("http://127.0.0.1:3939/mcp?key=abc#frag").as_deref(),
        Some("http://127.0.0.1:3939")
    );
    assert_eq!(
        origin_of("https://user:pw@example.com/x").as_deref(),
        Some("https://example.com")
    );
    assert_eq!(
        origin_of("HTTP://Localhost:1/").as_deref(),
        Some("http://Localhost:1")
    );
    assert_eq!(origin_of("not an address"), None);
    assert_eq!(origin_of("://x"), None);
}

// ---- project .mcp.json files -----------------------------------------------------------

/// The old Node server's entry, as it sits in a repository's `.mcp.json`: the address has a
/// workspace id in its query, and there is a header naming the workspace.
const OLD_PROJECT_FILE: &str = r#"{
  "mcpServers": {
    "nexus": {
      "type": "http",
      "url": "http://127.0.0.1:3939/mcp?workspace=ws_SECRET123",
      "headers": { "X-Nexus-Workspace": "ws_SECRET123" }
    },
    "other": { "command": "other-server" }
  }
}
"#;

/// Words that must never reach a report: the old address, its query and its header.
const LEAKS: [&str; 5] = [
    "3939",
    "workspace",
    "ws_SECRET123",
    "X-Nexus-Workspace",
    "ws_",
];

struct Projects {
    old: PathBuf,
    clean: PathBuf,
    files: Vec<(PathBuf, Option<Vec<u8>>)>,
}

/// Claude Code's settings list six project folders: one with the old entry in its own
/// `.mcp.json`, one with a clean file, one with no file, one with a broken file, one with a
/// commented (JSONC) file, and two that are not real absolute folders.
fn projects(h: &Home) -> Projects {
    let make = |name: &str, file: Option<&str>| {
        let dir = h.root.join(name);
        fs::create_dir_all(&dir).unwrap();
        if let Some(text) = file {
            fs::write(dir.join(".mcp.json"), text).unwrap();
        }
        dir
    };
    let old = make("repo-old", Some(OLD_PROJECT_FILE));
    let clean = make(
        "repo-clean",
        Some(r#"{"mcpServers":{"other":{"command":"x"}}}"#),
    );
    let missing = make("repo-missing", None);
    let broken = make("repo-broken", Some("{ this is not json"));
    let commented = make(
        "repo-commented",
        Some("{ // the old one\n \"mcpServers\": {\"nexus\": {}} }"),
    );
    let mut projects = serde_json::Map::new();
    for dir in [&old, &clean, &missing, &broken, &commented] {
        projects.insert(dir.display().to_string(), json!({}));
    }
    projects.insert(h.root.join("gone").display().to_string(), json!({}));
    projects.insert("relative/repo".to_string(), json!({}));
    write(
        &file(h, AgentId::ClaudeCode),
        &serde_json::to_string_pretty(&json!({ "projects": projects })).unwrap(),
    );
    let files = [&old, &clean, &missing, &broken, &commented]
        .into_iter()
        .map(|dir| {
            let file = dir.join(".mcp.json");
            let bytes = fs::read(&file).ok();
            (file, bytes)
        })
        .collect();
    Projects { old, clean, files }
}

fn assert_projects_untouched(projects: &Projects) {
    for (file, bytes) in &projects.files {
        assert_eq!(&fs::read(file).ok(), bytes, "{} changed", file.display());
    }
}

#[test]
fn a_project_mcp_json_with_an_old_nexus_entry_is_counted_and_never_touched() {
    let h = home();
    let p = projects(&h);

    let seen = inspect(AgentId::ClaudeCode, &h.env, Some(target(TOKEN))).unwrap();
    assert_eq!(seen.project_entries, 1, "only the old entry counts");
    assert_eq!(seen.project_folders, vec![p.old.clone()]);
    assert!(!seen.project_folders.contains(&p.clean));

    let connected = connect(AgentId::ClaudeCode, &h.env, target(TOKEN), Replace::No).unwrap();
    assert_eq!(connected.project_entries, 1);
    assert_eq!(connected.project_folders, vec![p.old.clone()]);
    assert_projects_untouched(&p);

    // Running it again changes nothing and still says so.
    let again = connect(AgentId::ClaudeCode, &h.env, target(TOKEN), Replace::No).unwrap();
    assert_eq!(again.action, Action::Unchanged);
    assert_eq!(again.project_folders, vec![p.old.clone()]);

    let removed = disconnect(AgentId::ClaudeCode, &h.env, target(TOKEN)).unwrap();
    assert_eq!(removed.action, Action::Removed);
    assert_eq!(removed.project_entries, 1);
    assert_eq!(removed.project_folders, vec![p.old.clone()]);
    assert_projects_untouched(&p);

    // Nothing a report holds has the old address, its query or its header.
    let text = format!("{seen:?} {connected:?} {again:?} {removed:?}");
    for leak in LEAKS {
        assert!(!text.contains(leak), "a report has {leak:?}: {text}");
    }
}

#[test]
fn project_files_are_only_read_when_they_are_small_real_files_in_real_folders() {
    let h = home();
    let big = h.root.join("repo-big");
    fs::create_dir_all(&big).unwrap();
    // Valid JSON with a nexus entry, but far larger than a settings file should be.
    let filler = " ".repeat(300 * 1024);
    fs::write(
        big.join(".mcp.json"),
        format!(r#"{{"mcpServers":{{"nexus":{{}}}}{filler}}}"#),
    )
    .unwrap();
    let dir_as_file = h.root.join("repo-dir");
    fs::create_dir_all(dir_as_file.join(".mcp.json")).unwrap();
    let bom = h.root.join("repo-bom");
    fs::create_dir_all(&bom).unwrap();
    fs::write(
        bom.join(".mcp.json"),
        "\u{feff}{\"mcpServers\":{\"nexus\":{}}}",
    )
    .unwrap();
    let mut projects = serde_json::Map::new();
    for dir in [&big, &dir_as_file, &bom] {
        projects.insert(dir.display().to_string(), json!({}));
    }
    write(
        &file(&h, AgentId::ClaudeCode),
        &serde_json::to_string(&json!({ "projects": projects })).unwrap(),
    );
    let seen = inspect(AgentId::ClaudeCode, &h.env, None).unwrap();
    assert_eq!(
        seen.project_folders,
        vec![bom.clone()],
        "too big and not-a-file are skipped; a byte-order mark is fine"
    );
}

#[test]
fn only_claude_code_has_project_files_and_other_agents_report_none() {
    let h = home();
    let _ = projects(&h);
    for agent in [
        AgentId::Codex,
        AgentId::OpenCode,
        AgentId::Cursor,
        AgentId::GeminiCli,
    ] {
        let seen = inspect(agent, &h.env, None).unwrap();
        assert_eq!(seen.project_entries, 0, "{agent:?}");
        assert!(seen.project_folders.is_empty());
    }
}
