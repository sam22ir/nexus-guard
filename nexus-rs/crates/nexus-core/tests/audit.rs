//! The global `audit.jsonl`: writer, size cap with rotation, and reader.

use nexus_core::audit::{AuditLog, AuditRecord};
use nexus_core::policy::Verdict;
use serde_json::Value;

fn record(op: &str) -> AuditRecord {
    AuditRecord {
        agent: "claude-code".to_string(),
        service: "linear".to_string(),
        account: Some("work".to_string()),
        operation: op.to_string(),
        decision: Verdict::Allow,
        reason: "read".to_string(),
        check: false,
    }
}

fn log_in(dir: &tempfile::TempDir, cap: u64) -> AuditLog {
    AuditLog::new(dir.path().join("audit.jsonl"), cap)
}

/// Node: "nexus_context records one secret-free allow line in the workspace audit log"
/// (account-guard) — ADAPT: one global file, exactly seven fields.
#[test]
fn a_line_has_exactly_the_seven_fields() {
    let dir = tempfile::tempdir().unwrap();
    let log = log_in(&dir, 1 << 20);
    log.append(&record("list_issues")).unwrap();
    let text = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    assert_eq!(text.lines().count(), 1);
    let line: Value = serde_json::from_str(text.trim_end()).unwrap();
    let mut keys: Vec<_> = line.as_object().unwrap().keys().cloned().collect();
    keys.sort();
    assert_eq!(
        keys,
        [
            "account",
            "agent",
            "decision",
            "operation",
            "reason",
            "service",
            "ts"
        ]
    );
    assert_eq!(line["decision"], "allow");
    let ts = line["ts"].as_str().unwrap();
    assert!(
        ts.ends_with('Z') && ts.contains('T') && ts.len() >= 20,
        "RFC 3339 UTC: {ts}"
    );
}

#[test]
fn an_unnamed_account_is_recorded_as_null() {
    let dir = tempfile::tempdir().unwrap();
    let log = log_in(&dir, 1 << 20);
    let mut r = record("x");
    r.account = None;
    log.append(&r).unwrap();
    let entries = log.read_all();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].account, None);
    assert_eq!(entries[0].service, "linear");
    assert_eq!(entries[0].decision, Verdict::Allow);
}

#[cfg(unix)]
#[test]
fn the_file_is_created_0600_and_an_open_one_is_tightened() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("audit.jsonl");
    let mode = || std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    let log = log_in(&dir, 1 << 20);
    log.append(&record("a")).unwrap();
    assert_eq!(mode(), 0o600);
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    log.append(&record("b")).unwrap();
    assert_eq!(mode(), 0o600);
}

/// Node: NEW (plan: "size-capped with rotation").
#[test]
fn rotation_keeps_the_file_under_its_cap_and_reading_stays_in_order() {
    let dir = tempfile::tempdir().unwrap();
    let cap = 1200;
    let log = log_in(&dir, cap);
    for i in 0..40 {
        log.append(&record(&format!("op-{i:02}"))).unwrap();
        assert!(
            std::fs::metadata(dir.path().join("audit.jsonl"))
                .unwrap()
                .len()
                <= cap
        );
    }
    assert!(
        dir.path().join("audit.jsonl.1").exists(),
        "the full file was rotated"
    );
    assert!(
        std::fs::metadata(dir.path().join("audit.jsonl.1"))
            .unwrap()
            .len()
            <= cap
    );
    let ops: Vec<String> = log.read_all().into_iter().map(|e| e.operation).collect();
    assert_eq!(ops.last().unwrap(), "op-39");
    let mut sorted = ops.clone();
    sorted.sort();
    assert_eq!(ops, sorted, "oldest first, across the rotation");
    assert!(
        ops.len() > 5 && ops.len() < 40,
        "one rotated generation is kept, older ones are dropped: {}",
        ops.len()
    );
    let recent: Vec<String> = log
        .read_recent(3)
        .into_iter()
        .map(|e| e.operation)
        .collect();
    assert_eq!(recent, ["op-37", "op-38", "op-39"]);
}

/// Node: NEW — a crash can cut the last line short; the reader keeps everything else.
#[test]
fn the_reader_skips_malformed_lines() {
    let dir = tempfile::tempdir().unwrap();
    let log = log_in(&dir, 1 << 20);
    log.append(&record("good-1")).unwrap();
    let path = dir.path().join("audit.jsonl");
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("not json at all\n{\"ts\":\"x\"}\n\n");
    std::fs::write(&path, &text).unwrap();
    log.append(&record("good-2")).unwrap();
    let mut text = std::fs::read_to_string(&path).unwrap();
    text.push_str("{\"ts\":\"2026-01-01T00:00:00Z\",\"agent\":\"a\",\"serv"); // cut off mid-line
    std::fs::write(&path, &text).unwrap();
    let ops: Vec<String> = log.read_all().into_iter().map(|e| e.operation).collect();
    assert_eq!(ops, ["good-1", "good-2"]);
}

#[test]
fn a_missing_file_reads_as_empty() {
    let dir = tempfile::tempdir().unwrap();
    assert!(log_in(&dir, 100).read_all().is_empty());
}

/// Node: NEW (suggested by the agent-supplied fields: label, operation) — values are
/// capped and cannot break the one-line-per-record format.
#[test]
fn agent_supplied_text_is_capped_and_cannot_forge_a_second_line() {
    let dir = tempfile::tempdir().unwrap();
    let log = log_in(&dir, 1 << 20);
    let mut r = record(&"x".repeat(5000));
    r.account = Some("a\"}\n{\"forged\":true}".to_string());
    r.reason = "line one\nline two\u{7}".to_string();
    log.append(&r).unwrap();
    let text = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    assert_eq!(text.lines().count(), 1);
    let entries = log.read_all();
    assert_eq!(entries.len(), 1);
    assert!(entries[0].operation.chars().count() <= 256);
    assert!(!entries[0].reason.contains('\n') && !entries[0].reason.contains('\u{7}'));
}

#[test]
fn appending_to_a_path_that_is_a_folder_is_an_error() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir(dir.path().join("audit.jsonl")).unwrap();
    assert!(log_in(&dir, 100).append(&record("x")).is_err());
}

#[test]
fn concurrent_appends_each_land_as_one_whole_line() {
    let dir = tempfile::tempdir().unwrap();
    let log = log_in(&dir, 1 << 20);
    std::thread::scope(|s| {
        for t in 0..4 {
            let log = &log;
            s.spawn(move || {
                for i in 0..25 {
                    log.append(&record(&format!("t{t}-{i}"))).unwrap();
                }
            });
        }
    });
    assert_eq!(log.read_all().len(), 100);
}

/// Audit finding F41 (a byte slice that could panic on a multi-byte character): the caps count
/// characters, so text made only of two-, three- and four-byte characters is cut between
/// characters and the line stays valid.
#[test]
fn multi_byte_text_is_capped_by_characters_and_never_panics() {
    let dir = tempfile::tempdir().unwrap();
    let log = log_in(&dir, 1 << 20);
    for unit in ["é", "日", "😀", "e\u{301}"] {
        let mut r = record(&unit.repeat(1000));
        r.agent = unit.repeat(1000);
        r.service = unit.repeat(1000);
        r.account = Some(unit.repeat(1000));
        log.append(&r).unwrap();
    }
    let entries = log.read_all();
    assert_eq!(entries.len(), 4);
    for entry in &entries {
        for text in [&entry.agent, &entry.service, &entry.operation] {
            assert!(text.chars().count() <= 256, "{}", text.chars().count());
            assert!(!text.is_empty());
        }
    }
    let text = std::fs::read_to_string(dir.path().join("audit.jsonl")).unwrap();
    assert_eq!(text.lines().count(), 4);
}
