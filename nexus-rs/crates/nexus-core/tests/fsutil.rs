//! The one shared atomic-write helper.

use nexus_core::fsutil::atomic_write;

fn names(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// Node: NEW (plan: "make one atomic-write helper that creates files `0600`").
#[cfg(unix)]
#[test]
fn a_new_file_is_created_0600() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    atomic_write(&path, b"{}").unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"{}");
}

#[cfg(unix)]
#[test]
fn overwriting_a_world_readable_file_leaves_a_0600_file() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("accounts.json");
    std::fs::write(&path, "old").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    atomic_write(&path, b"new").unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"new");
}

#[test]
fn it_replaces_the_file_and_leaves_no_temporary_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("modes.json");
    for text in ["one", "two", "three"] {
        atomic_write(&path, text.as_bytes()).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
    }
    assert_eq!(names(dir.path()), ["modes.json"]);
}

#[test]
fn a_failed_write_changes_nothing_and_leaves_no_temporary_files() {
    let dir = tempfile::tempdir().unwrap();
    let target = dir.path().join("a-folder");
    std::fs::create_dir(&target).unwrap();
    assert!(atomic_write(&target, b"x").is_err());
    assert_eq!(names(dir.path()), ["a-folder"]);
    // A missing parent is an error too: callers create the folder first.
    assert!(atomic_write(&dir.path().join("missing").join("f"), b"x").is_err());
}

#[cfg(unix)]
#[test]
fn new_folders_are_created_0700() {
    use nexus_core::fsutil::create_private_dir_all;
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let deep = dir.path().join("a").join("b");
    create_private_dir_all(&deep).unwrap();
    assert_eq!(
        std::fs::metadata(&deep).unwrap().permissions().mode() & 0o777,
        0o700
    );
    create_private_dir_all(&deep).unwrap(); // already there is fine
}
