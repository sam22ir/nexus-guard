//! A guard for the code that writes outside Nexus's own config folder or runs a program
//! (agent settings files, login-service files, `systemctl`, `launchctl`, `schtasks`).
//!
//! In a test build every such write must land under the system temp folder, and the real
//! program runner must never be called: a test that gets either wrong panics instead of
//! touching the developer's real `~/.claude.json`, `~/.codex`, `~/.config/systemd` and so
//! on. In a normal build both are no-ops.

use std::path::Path;

/// Called with the target of every write that is not in Nexus's own folder.
pub fn forbid_real_path(path: &Path) {
    #[cfg(test)]
    {
        let temp = lenient_canonical(&std::env::temp_dir());
        let target = lenient_canonical(path);
        assert!(
            target.starts_with(&temp),
            "a test tried to write outside the temp folder: {}",
            path.display()
        );
    }
    #[cfg(not(test))]
    let _ = path;
}

/// Called before a real program is run.
pub fn forbid_real_command(program: &str) {
    #[cfg(test)]
    panic!("a test tried to run `{program}` for real; use the fake runner");
    #[cfg(not(test))]
    let _ = program;
}

/// The canonical form of the closest existing ancestor, with the rest appended, so a path
/// that does not exist yet (or sits behind a symlinked temp folder, as on macOS) compares
/// correctly.
#[cfg(test)]
fn lenient_canonical(path: &Path) -> std::path::PathBuf {
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let mut rest = Vec::new();
    let mut probe = absolute.as_path();
    loop {
        if let Ok(real) = std::fs::canonicalize(probe) {
            return rest.iter().rev().fold(real, |acc, part| acc.join(part));
        }
        match (probe.parent(), probe.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                probe = parent;
            }
            _ => return absolute,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_under_the_temp_folder_is_allowed() {
        let dir = tempfile::tempdir().unwrap();
        forbid_real_path(&dir.path().join("new").join("file.json"));
    }

    #[test]
    #[should_panic(expected = "outside the temp folder")]
    fn the_real_home_folder_is_refused() {
        let home = std::env::var_os("HOME")
            .or_else(|| std::env::var_os("USERPROFILE"))
            .map(std::path::PathBuf::from)
            .expect("a home folder");
        forbid_real_path(&home.join(".claude.json"));
    }

    #[test]
    #[should_panic(expected = "for real")]
    fn running_a_real_program_is_refused() {
        forbid_real_command("systemctl");
    }
}
