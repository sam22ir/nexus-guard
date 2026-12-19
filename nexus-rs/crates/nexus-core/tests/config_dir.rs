//! Where Nexus keeps its files, per OS. Ported from `mcp/config-dir.test.mjs` and
//! `config_dir_per_platform` in src-tauri; the variable lookup is injected so no test
//! touches the real environment.

use std::path::PathBuf;

use nexus_core::config_dir::{
    ConfigDirError, ConfigPaths, OLD_APP_FILES, Platform, config_dir_for, home_dir_for,
};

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
        PathBuf::from("/home/u/.config/nexus-guard/v1")
    );
    assert_eq!(
        dir(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "/home/u/cfg")]),
        PathBuf::from("/home/u/cfg/nexus-guard/v1")
    );
    assert_eq!(
        dir(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "relative")]),
        PathBuf::from("/home/u/.config/nexus-guard/v1"),
        "a relative XDG path is ignored"
    );
    assert_eq!(
        dir(&[("HOME", "/home/u"), ("XDG_CONFIG_HOME", "  ")]),
        PathBuf::from("/home/u/.config/nexus-guard/v1")
    );
}

/// Node: "config folder: macOS uses Application Support" (config-dir) — KEEP.
#[test]
fn macos_uses_application_support() {
    let dir = |pairs| config_dir_for(Platform::MacOs, vars(pairs)).unwrap();
    assert_eq!(
        dir(&[("HOME", "/Users/u")]),
        PathBuf::from("/Users/u/Library/Application Support/nexus-guard/v1")
    );
    assert_eq!(
        dir(&[("HOME", "/Users/u"), ("XDG_CONFIG_HOME", "/x")]),
        PathBuf::from("/Users/u/Library/Application Support/nexus-guard/v1")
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
        PathBuf::from(r"C:\Users\u\AppData\Roaming")
            .join("nexus-guard")
            .join("v1")
    );
    assert_eq!(
        dir(&[("USERPROFILE", r"C:\Users\u")]),
        PathBuf::from(r"C:\Users\u")
            .join("AppData")
            .join("Roaming")
            .join("nexus-guard")
            .join("v1")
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
        PathBuf::from("/h/.config/nexus-guard/v1")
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
        PathBuf::from("/cfg/added-services.json")
    );
}

/// NEW (M5): the old Node/Tauri app keeps `custom-services.json`, `write-grants.json` and
/// `binding-scopes.json` in `nexus-guard`. The default folder is a subfolder, so the two
/// programs never share one, and no file this program names is called like an old one.
#[test]
fn the_default_folder_is_a_subfolder_clear_of_the_old_apps_files() {
    let old_app = |platform, pairs| {
        let dir = config_dir_for(platform, vars(pairs)).unwrap();
        assert_eq!(dir.file_name().unwrap(), "v1", "{platform:?}");
        dir.parent().unwrap().to_path_buf()
    };
    assert!(old_app(Platform::Linux, &[("HOME", "/h")]).ends_with(".config/nexus-guard"));
    assert!(
        old_app(Platform::MacOs, &[("HOME", "/h")]).ends_with("Application Support/nexus-guard")
    );
    assert!(old_app(Platform::Windows, &[("APPDATA", "/a")]).ends_with("nexus-guard"));

    let paths = ConfigPaths::new(PathBuf::from("/cfg"));
    let ours = [
        paths.accounts(),
        paths.modes(),
        paths.audit(),
        paths.custom_services(),
    ];
    for file in ours {
        let name = file.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            !OLD_APP_FILES.contains(&name.as_str()),
            "{name} is the old app's file name"
        );
    }
}
