//! Where Nexus keeps its files. Ported from `mcp/config-dir.mjs` and `config_dir_for` in
//! src-tauri; the variable lookup is a parameter so tests never touch the environment.
//!
//! - Linux:   `$XDG_CONFIG_HOME/nexus-guard/v1`, else `~/.config/nexus-guard/v1`
//! - macOS:   `~/Library/Application Support/nexus-guard/v1`
//! - Windows: `%APPDATA%\nexus-guard\v1`
//!
//! `NEXUS_CONFIG_DIR` overrides all of them and is used exactly as given.
//!
//! The `v1` subfolder keeps this program out of the folder the old Node/Tauri app uses
//! (`nexus-guard` itself), which holds that app's `custom-services.json`,
//! `write-grants.json` and `binding-scopes.json` ([`OLD_APP_FILES`]). Nothing here reads,
//! writes or deletes those.

use std::path::PathBuf;

const APP_DIR: &str = "nexus-guard";
/// The subfolder of [`APP_DIR`] this program uses. The old app keeps its own files one
/// level up.
const VERSION_DIR: &str = "v1";

/// Files the old Node/Tauri app keeps in the `nexus-guard` folder. This program never
/// touches them, and none of its own files has one of these names (a test pins both).
pub const OLD_APP_FILES: [&str; 3] = [
    "custom-services.json",
    "write-grants.json",
    "binding-scopes.json",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Linux,
    MacOs,
    Windows,
}

impl Platform {
    pub fn current() -> Platform {
        if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOs
        } else {
            Platform::Linux
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigDirError {
    /// No home folder could be found. Nexus will not guess a folder such as the temp dir.
    NoHome,
}

impl std::fmt::Display for ConfigDirError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Nexus could not find your home folder, so it has nowhere safe to keep its files. Set NEXUS_CONFIG_DIR to a folder you own."
        )
    }
}

impl std::error::Error for ConfigDirError {}

/// A variable that is set to something other than blank.
fn set(var: &impl Fn(&str) -> Option<String>, key: &str) -> Option<String> {
    var(key).filter(|v| !v.trim().is_empty())
}

/// The user's home folder: `HOME`, then `USERPROFILE` (Windows).
pub fn home_dir_for(var: impl Fn(&str) -> Option<String>) -> Option<PathBuf> {
    set(&var, "HOME")
        .or_else(|| set(&var, "USERPROFILE"))
        .map(PathBuf::from)
}

pub fn config_dir_for(
    platform: Platform,
    var: impl Fn(&str) -> Option<String>,
) -> Result<PathBuf, ConfigDirError> {
    if let Some(explicit) = set(&var, "NEXUS_CONFIG_DIR") {
        let explicit = PathBuf::from(explicit.trim());
        return Ok(std::path::absolute(&explicit).unwrap_or(explicit));
    }
    match platform {
        Platform::Windows => {
            let roaming = match set(&var, "APPDATA") {
                Some(appdata) => PathBuf::from(appdata),
                None => home_dir_for(&var)
                    .ok_or(ConfigDirError::NoHome)?
                    .join("AppData")
                    .join("Roaming"),
            };
            Ok(roaming.join(APP_DIR).join(VERSION_DIR))
        }
        Platform::MacOs => Ok(home_dir_for(&var)
            .ok_or(ConfigDirError::NoHome)?
            .join("Library")
            .join("Application Support")
            .join(APP_DIR)
            .join(VERSION_DIR)),
        Platform::Linux => {
            // A relative XDG path is ignored, as the spec says. Checked by hand so the
            // rule is the same on every host OS.
            if let Some(xdg) = set(&var, "XDG_CONFIG_HOME").filter(|v| v.starts_with('/')) {
                return Ok(PathBuf::from(xdg).join(APP_DIR).join(VERSION_DIR));
            }
            Ok(home_dir_for(&var)
                .ok_or(ConfigDirError::NoHome)?
                .join(".config")
                .join(APP_DIR)
                .join(VERSION_DIR))
        }
    }
}

/// The config folder for this machine, read from the real environment.
pub fn nexus_config_dir() -> Result<PathBuf, ConfigDirError> {
    config_dir_for(Platform::current(), |key| std::env::var(key).ok())
}

/// Every file Nexus keeps in its config folder. Nothing here is ever read from, or
/// written to, a project folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigPaths {
    dir: PathBuf,
}

impl ConfigPaths {
    pub fn new(dir: PathBuf) -> Self {
        ConfigPaths { dir }
    }

    pub fn from_env() -> Result<Self, ConfigDirError> {
        nexus_config_dir().map(Self::new)
    }

    pub fn dir(&self) -> PathBuf {
        self.dir.clone()
    }

    /// Which accounts exist: id, service, label.
    pub fn accounts(&self) -> PathBuf {
        self.dir.join("accounts.json")
    }

    /// Which accounts have been switched to safe-writes. Kept apart from the account
    /// list so a damaged file can only ever mean "read-only", never "no accounts".
    pub fn modes(&self) -> PathBuf {
        self.dir.join("modes.json")
    }

    pub fn audit(&self) -> PathBuf {
        self.dir.join("audit.jsonl")
    }

    /// Services the user added by hand. Not `custom-services.json`: that name belongs to
    /// the old app, which may share this folder when `NEXUS_CONFIG_DIR` points at it.
    pub fn custom_services(&self) -> PathBuf {
        self.dir.join("added-services.json")
    }
}
