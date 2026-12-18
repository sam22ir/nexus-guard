//! The app's own small settings file, `app-settings.json` in the config folder. It holds
//! only the theme and whether the first-run screen was finished; nothing secret.

use std::path::PathBuf;

use nexus_core::config_dir::ConfigPaths;
use nexus_core::fsutil::{atomic_write, create_private_dir_all};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemePref {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePref {
    pub const ALL: [ThemePref; 3] = [ThemePref::System, ThemePref::Light, ThemePref::Dark];

    pub fn label(self) -> &'static str {
        match self {
            ThemePref::System => "Match the system",
            ThemePref::Light => "Light",
            ThemePref::Dark => "Dark",
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub theme: ThemePref,
    pub first_run_done: bool,
}

pub fn prefs_path(paths: &ConfigPaths) -> PathBuf {
    paths.dir().join("app-settings.json")
}

/// A missing, damaged or unreadable file means the defaults; it never blocks the app.
pub fn load(paths: &ConfigPaths) -> Prefs {
    std::fs::read_to_string(prefs_path(paths))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

pub fn save(paths: &ConfigPaths, prefs: &Prefs) -> Result<(), String> {
    let body = serde_json::to_vec_pretty(prefs).map_err(|e| e.to_string())?;
    create_private_dir_all(&paths.dir())
        .and_then(|()| atomic_write(&prefs_path(paths), &body))
        .map_err(|e| format!("Could not save the app settings: {e}"))
}
