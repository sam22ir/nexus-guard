//! The port and token made at first run, and the token's own behaviour.

use nexus_core::config_dir::ConfigPaths;
use nexus_mcp::local::{AccessError, AccessToken, LocalAccess, bearer_of};
use tempfile::TempDir;

fn paths() -> (TempDir, ConfigPaths) {
    let dir = TempDir::new().unwrap();
    let paths = ConfigPaths::new(dir.path().join("nexus-guard"));
    (dir, paths)
}

/// Plan: "listen port chosen randomly at first run and stored in the config folder",
/// "random bearer token generated at first run, stored 0600".
#[test]
fn first_run_makes_a_port_and_a_token_and_later_runs_keep_them() {
    let (_dir, paths) = paths();
    let first = LocalAccess::load_or_create(&paths).unwrap();
    assert!((20_000..32_000).contains(&first.port()), "{}", first.port());
    assert_eq!(first.token().expose().len(), 64);
    assert!(
        first
            .token()
            .expose()
            .bytes()
            .all(|b| b.is_ascii_hexdigit())
    );
    assert_eq!(
        first.url(),
        format!("http://127.0.0.1:{}/mcp", first.port())
    );

    let second = LocalAccess::load_or_create(&paths).unwrap();
    assert_eq!(second.port(), first.port());
    assert_eq!(second.token().expose(), first.token().expose());
}

#[cfg(unix)]
#[test]
fn the_settings_file_and_folder_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let (_dir, paths) = paths();
    LocalAccess::load_or_create(&paths).unwrap();
    let file = std::fs::metadata(LocalAccess::path(&paths)).unwrap();
    assert_eq!(file.permissions().mode() & 0o777, 0o600);
    let folder = std::fs::metadata(paths.dir()).unwrap();
    assert_eq!(folder.permissions().mode() & 0o077, 0, "folder is private");
}

#[test]
fn two_first_runs_get_different_tokens() {
    let (_a, one) = paths();
    let (_b, two) = paths();
    let a = LocalAccess::load_or_create(&one).unwrap();
    let b = LocalAccess::load_or_create(&two).unwrap();
    assert_ne!(a.token().expose(), b.token().expose());
}

/// A damaged settings file is an error and is never overwritten (agents' configs hold the
/// old token; silently making a new one would lock them out without a word).
#[test]
fn a_damaged_settings_file_is_an_error_and_is_left_alone() {
    let (_dir, paths) = paths();
    LocalAccess::load_or_create(&paths).unwrap();
    let path = LocalAccess::path(&paths);
    for bad in [
        "not json",
        r#"{"version":1,"port":80,"token":"0123456789abcdef0123456789abcdef"}"#,
        r#"{"version":1,"port":20000,"token":"short"}"#,
    ] {
        std::fs::write(&path, bad).unwrap();
        let error = LocalAccess::load_or_create(&paths).unwrap_err();
        assert!(matches!(error, AccessError::Damaged(_)), "{bad}: {error}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), bad);
    }
}

#[test]
fn a_taken_port_is_reported_not_silently_changed() {
    let (_dir, paths) = paths();
    let access = LocalAccess::load_or_create(&paths).unwrap();
    let holder = access.bind().unwrap();
    let error = access.bind().unwrap_err();
    assert!(
        matches!(error, AccessError::PortInUse(p) if p == access.port()),
        "{error}"
    );
    drop(holder);
    access.bind().unwrap();
    // Nothing was rewritten.
    assert_eq!(
        LocalAccess::load_or_create(&paths).unwrap().port(),
        access.port()
    );
}

#[test]
fn the_server_listens_on_loopback_only() {
    let (_dir, paths) = paths();
    let access = LocalAccess::load_or_create(&paths).unwrap();
    let listener = access.bind().unwrap();
    assert!(listener.local_addr().unwrap().ip().is_loopback());
}

#[test]
fn the_token_compares_exactly_and_never_prints() {
    let access = LocalAccess::new(25_000, "abcdef0123456789abcdef0123456789");
    let token: &AccessToken = access.token();
    assert!(token.matches("abcdef0123456789abcdef0123456789"));
    for wrong in [
        "",
        "abcdef0123456789abcdef012345678",
        "abcdef0123456789abcdef01234567890",
        "ABCDEF0123456789ABCDEF0123456789",
    ] {
        assert!(!token.matches(wrong), "{wrong}");
    }
    assert!(!format!("{token:?}").contains("abcdef"));
    assert!(!format!("{access:?}").contains("abcdef"));
}

#[test]
fn bearer_values_are_parsed() {
    assert_eq!(bearer_of("Bearer abc"), Some("abc"));
    assert_eq!(bearer_of("bearer   abc "), Some("abc"));
    assert_eq!(bearer_of("Bearer"), None);
    assert_eq!(bearer_of("Bearer   "), None);
    assert_eq!(bearer_of("Basic abc"), None);
    assert_eq!(bearer_of("abc"), None);
}

/// The control panel only reads: `load` never makes the file, and reads what the server made.
#[test]
fn load_reads_without_creating() {
    let (_dir, paths) = paths();
    assert!(LocalAccess::load(&paths).unwrap().is_none());
    assert!(
        !LocalAccess::path(&paths).exists(),
        "load must not create it"
    );

    let made = LocalAccess::load_or_create(&paths).unwrap();
    let read = LocalAccess::load(&paths)
        .unwrap()
        .expect("the file exists now");
    assert_eq!(read.port(), made.port());
    assert_eq!(read.token().expose(), made.token().expose());
}

#[test]
fn load_reports_a_damaged_file_and_leaves_it_alone() {
    let (_dir, paths) = paths();
    std::fs::create_dir_all(paths.dir()).unwrap();
    std::fs::write(LocalAccess::path(&paths), "not json").unwrap();
    assert!(matches!(
        LocalAccess::load(&paths),
        Err(AccessError::Damaged(_))
    ));
    assert_eq!(
        std::fs::read_to_string(LocalAccess::path(&paths)).unwrap(),
        "not json"
    );
}
