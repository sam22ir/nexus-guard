//! Where Nexus keeps its files, per OS. Ported from `mcp/config-dir.test.mjs` and
//! `config_dir_per_platform` in src-tauri; the variable lookup is injected so no test
//! touches the real environment.

use std::path::PathBuf;

use nexus_core::config_dir::{ConfigDirError, ConfigPaths, Platform, config_dir_for, home_dir_for};

fn vars(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
    move |key| {
        pairs
            .iter()
            .find(|(k, _)| *k == key)
            .map(|(_, v)| (*v).to_string())
    }
}

/// Node: "config folder: Linux uses XDG_CONFIG_HOME, else ~/.config" (config-dir) — KEEP.
#[test]
fn linux_uses_xdg_config_home_else_dot_config() {
    let dir = |pairs| config_dir_for(Platform::Linux, vars(pairs)).unwrap();
    assert_eq!(
        dir(&[("HOME", "/home/u")]),
        PathBuf::from("/home/u/.config/nexus-guard")
    );
    assert_eq!(
        dir(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "/home/u/cfg")]),
        PathBuf::from("/home/u/cfg/nexus-guard")
    );
    assert_eq!(
        dir(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "relative")]),
        PathBuf::from("/home/u/.config/nexus-guard"),
        "a relative XDG path is ignored"
    );
    assert_eq!(
        dir(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "  ")]),
        PathBuf::from("/home/u/.config/nexus-guard")
    );
}

/// Node: "config folder: macOS uses Application Support" (config-dir) — KEEP.
#[test]
fn macos_uses_application_support() {
    let dir = |pairs| config_dir_for(Platform::MacOs, vars(pairs)).unwrap();
    assert_eq!(
        dir(&[("HOME", "/Users/u")]),
        PathBuf::from("/Users/u/Library/Application Support/nexus-guard")
    );
    assert_eq!(
        dir(&[("HOME", "/Users/u"), ("XDG_CONFIG_HOME", "/x")]),
        PathBuf::from("/Users/u/Library/Application Support/nexus-guard")
    );
}

/// Node: "config folder: Windows uses APPDATA, else the profile's Roaming folder"
/// (config-dir) — KEEP. Expected values are built with `join` so the test also holds on
/// a Linux or macOS host.
#[test]
fn windows_uses_appdata_else_the_roaming_folder() {
    let dir = |pairs| config_dir_for(Platform::Windows, vars(pairs)).unwrap();
    assert_eq!(
        dir(&[("APPDATA", r"C:\Users\u\AppData\Roaming")]),
        PathBuf::from(r"C:\Users\u\AppData\Roaming").join("nexus-guard")
    );
    assert_eq!(
        dir(&[("USERPROFILE", r"C:\Users\u")]),
        PathBuf::from(r"C:\Users\u")
            .join("AppData")
            .join("Roaming")
            .join("nexus-guard")
    );
}

/// Node: "config folder: NEXUS_CONFIG_DIR wins everywhere" (config-dir) — KEEP.
#[test]
fn nexus_config_dir_wins_everywhere_and_is_made_absolute() {
    let absolute = std::env::temp_dir().join("custom dir");
    let text: &'static str = Box::leak(absolute.to_string_lossy().into_owned().into_boxed_str());
    for platform in [Platform::Linux, Platform::MacOs, Platform::Windows] {
        let var = |key: &str| match key {
            "HOME" => Some("/home/u".to_string()),
            "APPDATA" => Some("C:\\x".to_string()),
            "NEXUS_CONFIG_DIR" => Some(format!("  {text}  ")),
            _ => None,
        };
        assert_eq!(
            config_dir_for(platform, var).unwrap(),
            absolute,
            "{platform:?}"
        );
    }
    let relative =
        config_dir_for(Platform::Linux, vars(&[("NEXUS_CONFIG_DIR", "some/rel")])).unwrap();
    assert_eq!(relative, std::path::absolute("some/rel").unwrap());
    // A blank override is no override.
    assert_eq!(
        config_dir_for(
            Platform::Linux,
            vars(&[("HOME", "/h"), ("NEXUS_CONFIG_DIR", "   ")])
        )
        .unwrap(),
        PathBuf::from("/h/.config/nexus-guard")
    );
}

/// Node: "home folder: HOME, then USERPROFILE" (config-dir) — KEEP.
#[test]
fn home_is_home_then_userprofile() {
    assert_eq!(
        home_dir_for(vars(&[("HOME", "/home/u"), ("USERPROFILE", r"C:\Users\u")])),
        Some(PathBuf::from("/home/u"))
    );
    assert_eq!(
        home_dir_for(vars(&[("HOME", ""), ("USERPROFILE", r"C:\Users\u")])),
        Some(PathBuf::from(r"C:\Users\u"))
    );
    assert_eq!(home_dir_for(vars(&[])), None);
}

/// Node: NEW — src-tauri fell back to the temp folder when there was no home; a config
/// folder in a world-writable temp folder is worse than an error.
#[test]
fn no_home_is_an_error_not_a_temp_folder() {
    assert_eq!(
        config_dir_for(Platform::Linux, vars(&[])),
        Err(ConfigDirError::NoHome)
    );
    assert_eq!(
        config_dir_for(Platform::MacOs, vars(&[])),
        Err(ConfigDirError::NoHome)
    );
    assert_eq!(
        config_dir_for(Platform::Windows, vars(&[])),
        Err(ConfigDirError::NoHome)
    );
    // Windows with APPDATA needs no home.
    assert!(config_dir_for(Platform::Windows, vars(&[("APPDATA", r"C:\a")])).is_ok());
}

/// Node: "every settings file lives in the one config folder" (config-dir) — ADAPT: the
/// files are now `accounts.json`, `modes.json`, `audit.jsonl` and `custom-services.json`.
#[test]
fn every_file_lives_in_the_one_config_folder() {
    let paths = ConfigPaths::new(PathBuf::from("/cfg"));
    assert_eq!(paths.dir(), PathBuf::from("/cfg"));
    assert_eq!(paths.accounts(), PathBuf::from("/cfg/accounts.json"));
    assert_eq!(paths.modes(), PathBuf::from("/cfg/modes.json"));
    assert_eq!(paths.audit(), PathBuf::from("/cfg/audit.jsonl"));
    assert_eq!(
        paths.custom_services(),
        PathBuf::from("/cfg/custom-services.json")
    );
}
