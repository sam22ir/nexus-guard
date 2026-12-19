//! Writing Nexus into each coding agent's own settings file, and taking it out again.
//!
//! The file is edited directly, never through `claude mcp add --header` or any other
//! command: a command line would put the access token in argv and in shell history. Rules,
//! each pinned by a test:
//!
//! - Only the server named `nexus` is touched. Every other key, and the order and (for
//!   TOML) the comments and spacing around it, stay as they were.
//! - Before any change to an existing file its old bytes go to a `0600` backup next to it.
//!   A re-run that would change nothing writes nothing and makes no backup.
//! - A `nexus` entry that already points at this server is updated without asking. One that
//!   points anywhere else (the old Node server on port 3939, say) is replaced only when the
//!   caller says so ([`Replace::Yes`]); otherwise [`ConnectError::NeedsReplace`] says what it
//!   points at. A backup is made first either way.
//! - A file Nexus cannot parse exactly (JSON with comments, broken TOML, an unexpected
//!   layout) is left alone and the error says so, in fixed wording: no error quotes the file,
//!   because the file may hold tokens, and none repeats an old entry's address beyond
//!   `scheme://host:port`.
//! - The file is written `0600` (it now holds a token), by an atomic rename. A settings file
//!   that is a symlink (dotfile managers) is written through the link, not replaced by it.
//! - Project-level entries override the user-level one: Claude Code's
//!   `projects.*.mcpServers.nexus` in its own settings file, and a `nexus` entry in the
//!   `.mcp.json` of any project folder it lists. They are never edited, only counted (and
//!   the folders named), so the panel can say so. The `.mcp.json` files are only read: a
//!   missing, unreadable, oversized or unparseable one is skipped, and no report ever
//!   carries what is in one (the old server's address has a workspace id in its query).
//!
//! Every path comes from the [`AgentEnv`] passed in; nothing here reads the environment.

use std::fs;
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use toml_edit::{DocumentMut, InlineTable, Item, Table, TableLike};

use nexus_core::fsutil::atomic_write;

use crate::agents::{AgentEnv, AgentId};
use crate::guard;

/// The name Nexus registers itself under in every agent.
pub const ENTRY_NAME: &str = "nexus";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryState {
    /// The file has no `nexus` entry (or does not exist).
    Absent,
    /// An entry for this server with this token: nothing to do.
    Current,
    /// An entry for this server whose token or settings are out of date.
    Outdated,
    /// An entry that points somewhere else. `what` is `scheme://host:port`, or a short
    /// description when it is not an address.
    Other { what: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Inspection {
    pub file: PathBuf,
    pub file_exists: bool,
    pub state: EntryState,
    /// Projects that carry their own `nexus` entry (Claude Code only), in the settings
    /// file or in a project folder's `.mcp.json`.
    pub project_entries: usize,
    /// The folders whose own `.mcp.json` has one. Folder paths only.
    pub project_folders: Vec<PathBuf>,
}

/// Project-level `nexus` entries found while reading the settings file: they take priority
/// over the user-level one, and Nexus never edits them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overrides {
    /// Projects listed in the settings file that have their own `nexus` entry there.
    pub in_settings: usize,
    /// Project folders whose `.mcp.json` has a `nexus` entry. Folder paths only.
    pub folders: Vec<PathBuf>,
}

impl Overrides {
    pub fn count(&self) -> usize {
        self.in_settings + self.folders.len()
    }
}

/// How many project folders are looked in, and the largest `.mcp.json` that is read.
const MAX_PROJECT_FOLDERS: usize = 100;
const MAX_PROJECT_FILE_BYTES: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Replace {
    No,
    Yes,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectError {
    /// There is a `nexus` entry that points elsewhere; replacing it needs a yes.
    NeedsReplace {
        what: String,
    },
    /// Disconnect found a `nexus` entry that points elsewhere and left it.
    NotOurs {
        what: String,
    },
    /// Nexus will not edit this file; the text says why, in fixed words.
    Unsupported(String),
    NoHome,
    Io(String),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ConnectError::NeedsReplace { what } => write!(
                f,
                "There is already a server named nexus here that points at {what}."
            ),
            ConnectError::NotOurs { what } => write!(
                f,
                "The server named nexus here points at {what}, not at this Nexus, so it was left alone."
            ),
            ConnectError::Unsupported(why) => f.write_str(why),
            ConnectError::NoHome => f.write_str(
                "Nexus could not find your home folder, so it cannot find the agent's settings.",
            ),
            ConnectError::Io(why) => write!(f, "Could not read or write the settings file: {why}"),
        }
    }
}

impl std::error::Error for ConnectError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Added,
    Updated,
    Replaced,
    Removed,
    /// Already as wanted: the file was not touched.
    Unchanged,
}

/// What a connect or disconnect did. Holds no secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub agent: AgentId,
    pub action: Action,
    /// The file that was (or would have been) written.
    pub file: PathBuf,
    /// The copy of the old file, when the file existed and was changed.
    pub backup: Option<PathBuf>,
    pub project_entries: usize,
    pub project_folders: Vec<PathBuf>,
}

/// What to write.
#[derive(Debug, Clone, Copy)]
pub struct Target<'a> {
    pub url: &'a str,
    /// The access token. Used only to build the header; never returned or put in an error.
    pub token: &'a str,
    /// Unix seconds, for the backup's name.
    pub now: u64,
}

// ---- where the file is -----------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Json,
    Toml,
}

struct Spec {
    file: PathBuf,
    format: Format,
}

fn spec(agent: AgentId, env: &AgentEnv) -> Result<Spec, ConnectError> {
    let home = || env.home.clone().ok_or(ConnectError::NoHome);
    let (file, format) = match agent {
        AgentId::ClaudeCode => {
            let dir = match &env.claude_config_dir {
                Some(dir) => dir.clone(),
                None => home()?,
            };
            (dir.join(".claude.json"), Format::Json)
        }
        AgentId::Codex => {
            let dir = match &env.codex_home {
                Some(dir) => dir.clone(),
                None => home()?.join(".codex"),
            };
            (dir.join("config.toml"), Format::Toml)
        }
        AgentId::OpenCode => {
            let dir = match &env.xdg_config_home {
                Some(dir) => dir.join("opencode"),
                None => home()?.join(".config").join("opencode"),
            };
            let plain = dir.join("opencode.json");
            let commented = dir.join("opencode.jsonc");
            // A `.jsonc` file that is the only one there is the one OpenCode reads.
            let file = if !plain.exists() && commented.exists() {
                commented
            } else {
                plain
            };
            (file, Format::Json)
        }
        AgentId::Cursor => (home()?.join(".cursor").join("mcp.json"), Format::Json),
        AgentId::GeminiCli => (home()?.join(".gemini").join("settings.json"), Format::Json),
    };
    Ok(Spec { file, format })
}

/// The settings file Nexus would edit for this agent, if a home folder is known.
pub fn config_file(agent: AgentId, env: &AgentEnv) -> Option<PathBuf> {
    spec(agent, env).ok().map(|s| s.file)
}

// ---- reading and classifying -----------------------------------------------------------

/// `scheme://host:port` of an address, with any path, query (where the old server kept a
/// token), fragment and user info cut off. `None` when it is not an address.
pub fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.trim().split_once("://")?;
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '+')
    {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let host_port = authority.rsplit('@').next()?;
    (!host_port.is_empty()).then(|| format!("{}://{host_port}", scheme.to_lowercase()))
}

fn same_address(a: &str, b: &str) -> bool {
    a.trim().trim_end_matches('/') == b.trim().trim_end_matches('/')
}

fn describe_other(url: Option<&str>, has_command: bool) -> String {
    match url {
        Some(url) => origin_of(url).unwrap_or_else(|| "an address Nexus cannot read".to_string()),
        None if has_command => "a program it starts, not an address".to_string(),
        None => "something Nexus cannot describe".to_string(),
    }
}

fn read_text(path: &Path) -> Result<Option<String>, ConnectError> {
    match fs::read(path) {
        Ok(bytes) => String::from_utf8(bytes).map(Some).map_err(|_| {
            ConnectError::Unsupported(
                "The settings file is not plain text (UTF-8), so Nexus did not change it."
                    .to_string(),
            )
        }),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(ConnectError::Io(e.kind().to_string())),
    }
}

/// Follow a symlinked settings file to the file it points at, so the write goes there and
/// the link stays a link. A link that points nowhere is refused.
fn resolve_target(path: &Path) -> Result<PathBuf, ConnectError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => fs::canonicalize(path).map_err(|_| {
            ConnectError::Unsupported(
                "The settings file is a link that points at nothing, so Nexus did not change it."
                    .to_string(),
            )
        }),
        _ => Ok(path.to_path_buf()),
    }
}

/// Look at what the agent's file holds. `our_url` is this server's address, if it has one.
pub fn inspect(
    agent: AgentId,
    env: &AgentEnv,
    target: Option<Target<'_>>,
) -> Result<Inspection, ConnectError> {
    let spec = spec(agent, env)?;
    let file = resolve_target(&spec.file)?;
    let text = read_text(&file)?;
    let file_exists = text.is_some();
    let (state, overrides) = match (&text, spec.format) {
        (None, _) => (EntryState::Absent, Overrides::default()),
        (Some(text), Format::Json) => {
            let doc = JsonDoc::parse(text)?;
            check_layout(agent, &doc.root)?;
            let state = match doc.servers(agent) {
                Some(servers) => match servers.get(ENTRY_NAME) {
                    Some(entry) => classify_json(agent, entry, target),
                    None => EntryState::Absent,
                },
                None => EntryState::Absent,
            };
            (state, project_overrides(agent, &doc.root))
        }
        (Some(text), Format::Toml) => {
            let doc = parse_toml(text)?;
            let state = match toml_entry(&doc) {
                Some(entry) => classify_toml(entry, target),
                None => EntryState::Absent,
            };
            (state, Overrides::default())
        }
    };
    Ok(Inspection {
        file: spec.file,
        file_exists,
        state,
        project_entries: overrides.count(),
        project_folders: overrides.folders,
    })
}

// ---- connect and disconnect ------------------------------------------------------------

/// Write the `nexus` entry into the agent's settings file.
pub fn connect(
    agent: AgentId,
    env: &AgentEnv,
    target: Target<'_>,
    replace: Replace,
) -> Result<Change, ConnectError> {
    let spec = spec(agent, env)?;
    let file = resolve_target(&spec.file)?;
    let old = read_text(&file)?;
    let (edit, projects) = match spec.format {
        Format::Json => connect_json(agent, old.as_deref(), target, replace)?,
        Format::Toml => (
            connect_toml(old.as_deref(), target, replace)?,
            Overrides::default(),
        ),
    };
    finish(
        agent,
        &spec,
        &file,
        old.as_deref(),
        edit,
        projects,
        target.now,
    )
}

/// Take the `nexus` entry out, if it is this server's. Nothing else in the file changes.
pub fn disconnect(
    agent: AgentId,
    env: &AgentEnv,
    target: Target<'_>,
) -> Result<Change, ConnectError> {
    let spec = spec(agent, env)?;
    let file = resolve_target(&spec.file)?;
    let old = read_text(&file)?;
    let Some(old_text) = old.as_deref() else {
        return Ok(Change {
            agent,
            action: Action::Unchanged,
            file: spec.file,
            backup: None,
            project_entries: 0,
            project_folders: Vec::new(),
        });
    };
    let (edit, projects) = match spec.format {
        Format::Json => disconnect_json(agent, old_text, target)?,
        Format::Toml => (disconnect_toml(old_text, target)?, Overrides::default()),
    };
    finish(
        agent,
        &spec,
        &file,
        old.as_deref(),
        edit,
        projects,
        target.now,
    )
}

/// The result of an edit: the whole new text, or "nothing to change".
struct Edit {
    action: Action,
    new_text: Option<String>,
}

impl Edit {
    fn unchanged() -> Edit {
        Edit {
            action: Action::Unchanged,
            new_text: None,
        }
    }

    fn write(action: Action, text: String) -> Edit {
        Edit {
            action,
            new_text: Some(text),
        }
    }
}

fn finish(
    agent: AgentId,
    spec: &Spec,
    file: &Path,
    old: Option<&str>,
    edit: Edit,
    overrides: Overrides,
    now: u64,
) -> Result<Change, ConnectError> {
    let project_entries = overrides.count();
    let Some(new_text) = edit.new_text else {
        return Ok(Change {
            agent,
            action: edit.action,
            file: spec.file.clone(),
            backup: None,
            project_entries,
            project_folders: overrides.folders,
        });
    };
    let mut backup = None;
    if let Some(old) = old {
        backup = Some(make_backup(file, old.as_bytes(), now)?);
    } else if let Some(parent) = file.parent().filter(|p| !p.as_os_str().is_empty()) {
        guard::forbid_real_path(parent);
        fs::create_dir_all(parent).map_err(io_text)?;
    }
    guard::forbid_real_path(file);
    atomic_write(file, new_text.as_bytes()).map_err(io_text)?;
    Ok(Change {
        agent,
        action: edit.action,
        file: spec.file.clone(),
        backup,
        project_entries,
        project_folders: overrides.folders,
    })
}

fn io_text(error: std::io::Error) -> ConnectError {
    ConnectError::Io(error.kind().to_string())
}

/// Copy the old bytes to `<file>.nexus-backup-<unix time>` (a counter is added if that name
/// is taken), `0600`.
fn make_backup(file: &Path, bytes: &[u8], now: u64) -> Result<PathBuf, ConnectError> {
    let name = file
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "settings".to_string());
    for attempt in 0..1000u32 {
        let suffix = if attempt == 0 {
            String::new()
        } else {
            format!("-{attempt}")
        };
        let candidate = file.with_file_name(format!("{name}.nexus-backup-{now}{suffix}"));
        if candidate.exists() {
            continue;
        }
        guard::forbid_real_path(&candidate);
        atomic_write(&candidate, bytes).map_err(io_text)?;
        return Ok(candidate);
    }
    Err(ConnectError::Io("too many backups".to_string()))
}

// ---- JSON ------------------------------------------------------------------------------

const NOT_JSON: &str = "The settings file is not plain JSON (it may contain comments or a typo), so Nexus did not change it. Use Copy settings and add the entry yourself.";
const ODD_LAYOUT: &str = "The settings file has an unexpected layout where Nexus would add its entry, so Nexus did not change it. Use Copy settings and add the entry yourself.";
const OLD_OPENCODE: &str = "This OpenCode file uses the older layout (server names directly under \"mcp\"). Nexus writes the layout of OpenCode's current docs (\"mcp\" then \"servers\"), so it did not change the file. Use Copy settings and adapt it.";

/// A parsed JSON settings file plus the formatting to write it back in.
struct JsonDoc {
    root: Map<String, Value>,
    indent: String,
    trailing_newline: bool,
}

impl JsonDoc {
    fn parse(text: &str) -> Result<JsonDoc, ConnectError> {
        let body = text.strip_prefix('\u{feff}').unwrap_or(text);
        let root = if body.trim().is_empty() {
            Map::new()
        } else {
            match serde_json::from_str::<Value>(body) {
                Ok(Value::Object(map)) => map,
                _ => return Err(ConnectError::Unsupported(NOT_JSON.to_string())),
            }
        };
        Ok(JsonDoc {
            root,
            indent: detect_indent(body),
            trailing_newline: body.is_empty() || body.ends_with('\n'),
        })
    }

    fn empty() -> JsonDoc {
        JsonDoc {
            root: Map::new(),
            indent: "  ".to_string(),
            trailing_newline: true,
        }
    }

    /// The object that holds the servers, if it is there.
    fn servers(&self, agent: AgentId) -> Option<&Map<String, Value>> {
        let mut current = &self.root;
        for key in agent.json_servers_path() {
            current = current.get(*key)?.as_object()?;
        }
        Some(current)
    }

    /// The same, created if missing. An existing key that is not an object is refused.
    fn servers_mut(&mut self, agent: AgentId) -> Result<&mut Map<String, Value>, ConnectError> {
        let mut current = &mut self.root;
        for key in agent.json_servers_path() {
            let slot = current
                .entry((*key).to_string())
                .or_insert_with(|| Value::Object(Map::new()));
            current = slot
                .as_object_mut()
                .ok_or_else(|| ConnectError::Unsupported(ODD_LAYOUT.to_string()))?;
        }
        Ok(current)
    }

    fn render(&self) -> String {
        use serde::Serialize;
        let mut out = Vec::new();
        let formatter = serde_json::ser::PrettyFormatter::with_indent(self.indent.as_bytes());
        let mut serializer = serde_json::Serializer::with_formatter(&mut out, formatter);
        // Writing a map of values into memory cannot fail.
        let _ = self.root.serialize(&mut serializer);
        let mut text = String::from_utf8(out).unwrap_or_default();
        if self.trailing_newline {
            text.push('\n');
        }
        text
    }
}

/// The whitespace the file indents with: the first indented line's own, else two spaces.
fn detect_indent(text: &str) -> String {
    for line in text.lines().skip(1) {
        let indent: String = line
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        if !indent.is_empty() && line.trim_start().starts_with(['"', '{', '[']) {
            return indent;
        }
    }
    "  ".to_string()
}

/// Refuse a layout Nexus would corrupt. Only OpenCode has one: the older layout.
fn check_layout(agent: AgentId, root: &Map<String, Value>) -> Result<(), ConnectError> {
    if agent != AgentId::OpenCode {
        return Ok(());
    }
    let Some(Value::Object(mcp)) = root.get("mcp") else {
        return Ok(());
    };
    let old_style = !mcp.contains_key("servers")
        && mcp.values().any(|v| {
            v.as_object()
                .is_some_and(|o| o.contains_key("type") || o.contains_key("command"))
        });
    if old_style {
        return Err(ConnectError::Unsupported(OLD_OPENCODE.to_string()));
    }
    Ok(())
}

fn project_overrides(agent: AgentId, root: &Map<String, Value>) -> Overrides {
    let mut found = Overrides::default();
    if agent != AgentId::ClaudeCode {
        return found;
    }
    let Some(projects) = root.get("projects").and_then(Value::as_object) else {
        return found;
    };
    for project in projects.values() {
        if project
            .get("mcpServers")
            .and_then(Value::as_object)
            .is_some_and(|m| m.contains_key(ENTRY_NAME))
        {
            found.in_settings += 1;
        }
    }
    // The project's own `.mcp.json` is read, never written. Only a listed folder that is an
    // absolute path to a real directory is looked in, and only so many.
    for folder in projects.keys().take(MAX_PROJECT_FOLDERS) {
        let folder = Path::new(folder);
        if folder.is_absolute()
            && folder.is_dir()
            && project_file_has_nexus(&folder.join(".mcp.json"))
        {
            found.folders.push(folder.to_path_buf());
        }
    }
    found
}

/// Whether this `.mcp.json` has `mcpServers.nexus`. Anything that stops it being read
/// (missing, too big, not UTF-8, not JSON) counts as "no": a project file is somebody else's.
fn project_file_has_nexus(file: &Path) -> bool {
    let Ok(meta) = fs::metadata(file) else {
        return false;
    };
    if !meta.is_file() || meta.len() > MAX_PROJECT_FILE_BYTES {
        return false;
    }
    let Ok(text) = fs::read_to_string(file) else {
        return false;
    };
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    serde_json::from_str::<Value>(text)
        .ok()
        .and_then(|v| {
            v.get("mcpServers")
                .and_then(Value::as_object)
                .map(|m| m.contains_key(ENTRY_NAME))
        })
        .unwrap_or(false)
}

fn bearer(target: Target<'_>) -> String {
    format!("Bearer {}", target.token)
}

/// The entry's address, whichever key holds it (Gemini has `httpUrl` and `url`).
fn entry_url(agent: AgentId, entry: &Map<String, Value>) -> Option<&str> {
    entry
        .get(agent.url_key())
        .or_else(|| entry.get("url"))
        .or_else(|| entry.get("httpUrl"))
        .and_then(Value::as_str)
}

fn classify_json(agent: AgentId, entry: &Value, target: Option<Target<'_>>) -> EntryState {
    let Some(entry) = entry.as_object() else {
        return EntryState::Other {
            what: describe_other(None, false),
        };
    };
    let url = entry_url(agent, entry);
    let ours = matches!((url, target), (Some(url), Some(t)) if same_address(url, t.url));
    if !ours {
        return EntryState::Other {
            what: describe_other(url, entry.contains_key("command")),
        };
    }
    let Some(target) = target else {
        return EntryState::Outdated;
    };
    let wanted = agent.json_entry(target.url, &bearer(target));
    if managed_keys_match(entry, wanted.as_object().unwrap_or(&Map::new())) {
        EntryState::Current
    } else {
        EntryState::Outdated
    }
}

/// Does `entry` carry every key Nexus manages, with the managed value? `headers` is judged
/// by its `Authorization` alone, so a header the user added does not make it out of date.
fn managed_keys_match(entry: &Map<String, Value>, wanted: &Map<String, Value>) -> bool {
    wanted.iter().all(|(key, value)| match key.as_str() {
        "headers" | "http_headers" => {
            entry
                .get(key)
                .and_then(|h| h.get("Authorization"))
                .and_then(Value::as_str)
                == value.get("Authorization").and_then(Value::as_str)
        }
        _ => entry.get(key) == Some(value),
    })
}

/// Set Nexus's keys in an entry that is already this server's, keeping the user's others.
fn merge_managed(entry: &mut Map<String, Value>, wanted: &Map<String, Value>) {
    for (key, value) in wanted {
        match key.as_str() {
            "headers" | "http_headers" => {
                let headers = entry
                    .entry(key.clone())
                    .or_insert_with(|| Value::Object(Map::new()));
                if !headers.is_object() {
                    *headers = Value::Object(Map::new());
                }
                if let (Some(map), Some(auth)) =
                    (headers.as_object_mut(), value.get("Authorization"))
                {
                    map.insert("Authorization".to_string(), auth.clone());
                }
            }
            _ => {
                entry.insert(key.clone(), value.clone());
            }
        }
    }
}

fn connect_json(
    agent: AgentId,
    old: Option<&str>,
    target: Target<'_>,
    replace: Replace,
) -> Result<(Edit, Overrides), ConnectError> {
    let mut doc = match old {
        Some(text) => JsonDoc::parse(text)?,
        None => JsonDoc::empty(),
    };
    check_layout(agent, &doc.root)?;
    let projects = project_overrides(agent, &doc.root);
    let wanted = agent.json_entry(target.url, &bearer(target));
    let wanted_map = wanted.as_object().cloned().unwrap_or_default();

    let existing = doc
        .servers(agent)
        .and_then(|servers| servers.get(ENTRY_NAME))
        .cloned();
    let (action, existing_state) = match &existing {
        None => (Action::Added, EntryState::Absent),
        Some(entry) => {
            let state = classify_json(agent, entry, Some(target));
            let action = match state {
                EntryState::Current => return Ok((Edit::unchanged(), projects)),
                EntryState::Outdated => Action::Updated,
                _ => Action::Replaced,
            };
            (action, state)
        }
    };
    if let EntryState::Other { what } = &existing_state
        && replace == Replace::No
    {
        return Err(ConnectError::NeedsReplace { what: what.clone() });
    }
    let servers = doc.servers_mut(agent)?;
    match (action, servers.get_mut(ENTRY_NAME)) {
        (Action::Updated, Some(Value::Object(entry))) => merge_managed(entry, &wanted_map),
        _ => {
            servers.insert(ENTRY_NAME.to_string(), wanted);
        }
    }
    Ok((Edit::write(action, doc.render()), projects))
}

fn disconnect_json(
    agent: AgentId,
    old: &str,
    target: Target<'_>,
) -> Result<(Edit, Overrides), ConnectError> {
    let mut doc = JsonDoc::parse(old)?;
    check_layout(agent, &doc.root)?;
    let projects = project_overrides(agent, &doc.root);
    let Some(entry) = doc
        .servers(agent)
        .and_then(|servers| servers.get(ENTRY_NAME))
    else {
        return Ok((Edit::unchanged(), projects));
    };
    if let EntryState::Other { what } = classify_json(agent, entry, Some(target)) {
        return Err(ConnectError::NotOurs { what });
    }
    doc.servers_mut(agent)?.shift_remove(ENTRY_NAME);
    Ok((Edit::write(Action::Removed, doc.render()), projects))
}

// ---- TOML (Codex) ----------------------------------------------------------------------

const NOT_TOML: &str = "The settings file is not valid TOML, so Nexus did not change it. Use Copy settings and add the entry yourself.";
const ODD_TOML: &str = "The settings file has an unexpected layout where Nexus would add its entry, so Nexus did not change it. Use Copy settings and add the entry yourself.";

fn parse_toml(text: &str) -> Result<DocumentMut, ConnectError> {
    // The parser's own error quotes the line it failed on, which could hold a token:
    // it is dropped for fixed wording.
    text.parse::<DocumentMut>()
        .map_err(|_| ConnectError::Unsupported(NOT_TOML.to_string()))
}

fn toml_entry(doc: &DocumentMut) -> Option<&dyn TableLike> {
    doc.get("mcp_servers")?
        .as_table_like()?
        .get(ENTRY_NAME)?
        .as_table_like()
}

fn classify_toml(entry: &dyn TableLike, target: Option<Target<'_>>) -> EntryState {
    let url = entry.get("url").and_then(Item::as_str);
    let ours = matches!((url, target), (Some(url), Some(t)) if same_address(url, t.url));
    if !ours {
        return EntryState::Other {
            what: describe_other(url, entry.contains_key("command")),
        };
    }
    let Some(target) = target else {
        return EntryState::Outdated;
    };
    let header = entry
        .get("http_headers")
        .and_then(Item::as_table_like)
        .and_then(|h| h.get("Authorization"))
        .and_then(Item::as_str);
    if header == Some(bearer(target).as_str()) {
        EntryState::Current
    } else {
        EntryState::Outdated
    }
}

fn connect_toml(
    old: Option<&str>,
    target: Target<'_>,
    replace: Replace,
) -> Result<Edit, ConnectError> {
    let mut doc = match old {
        Some(text) => parse_toml(text)?,
        None => DocumentMut::new(),
    };
    let state = match toml_entry(&doc) {
        None if doc
            .get("mcp_servers")
            .is_some_and(|s| s.as_table_like().is_none()) =>
        {
            return Err(ConnectError::Unsupported(ODD_TOML.to_string()));
        }
        None => match doc
            .get("mcp_servers")
            .and_then(Item::as_table_like)
            .and_then(|s| s.get(ENTRY_NAME))
        {
            // `nexus = "..."`: present but not a table.
            Some(_) => EntryState::Other {
                what: describe_other(None, false),
            },
            None => EntryState::Absent,
        },
        Some(entry) => classify_toml(entry, Some(target)),
    };
    let action = match &state {
        EntryState::Current => return Ok(Edit::unchanged()),
        EntryState::Absent => Action::Added,
        EntryState::Outdated => Action::Updated,
        EntryState::Other { what } => {
            if replace == Replace::No {
                return Err(ConnectError::NeedsReplace { what: what.clone() });
            }
            Action::Replaced
        }
    };

    if doc.get("mcp_servers").is_none() {
        let mut servers = Table::new();
        servers.set_implicit(true);
        doc.insert("mcp_servers", Item::Table(servers));
    }
    let servers = doc
        .get_mut("mcp_servers")
        .and_then(Item::as_table_like_mut)
        .ok_or_else(|| ConnectError::Unsupported(ODD_TOML.to_string()))?;
    let bearer = bearer(target);
    if action == Action::Updated
        && let Some(entry) = servers
            .get_mut(ENTRY_NAME)
            .and_then(Item::as_table_like_mut)
    {
        entry.insert("url", toml_edit::value(target.url));
        set_header(entry, &bearer);
    } else {
        let mut entry = Table::new();
        entry.insert("url", toml_edit::value(target.url));
        set_header(&mut entry, &bearer);
        servers.insert(ENTRY_NAME, Item::Table(entry));
    }
    Ok(Edit::write(action, doc.to_string()))
}

/// Put `Authorization` into `http_headers`, keeping any other header already there.
fn set_header(entry: &mut dyn TableLike, bearer: &str) {
    if let Some(headers) = entry
        .get_mut("http_headers")
        .and_then(Item::as_table_like_mut)
    {
        headers.insert("Authorization", toml_edit::value(bearer));
        return;
    }
    let mut headers = InlineTable::new();
    headers.insert("Authorization", bearer.into());
    entry.insert("http_headers", toml_edit::value(headers));
}

fn disconnect_toml(old: &str, target: Target<'_>) -> Result<Edit, ConnectError> {
    let mut doc = parse_toml(old)?;
    let Some(entry) = toml_entry(&doc) else {
        return Ok(Edit::unchanged());
    };
    if let EntryState::Other { what } = classify_toml(entry, Some(target)) {
        return Err(ConnectError::NotOurs { what });
    }
    if let Some(servers) = doc.get_mut("mcp_servers").and_then(Item::as_table_like_mut) {
        servers.remove(ENTRY_NAME);
    }
    Ok(Edit::write(Action::Removed, doc.to_string()))
}
