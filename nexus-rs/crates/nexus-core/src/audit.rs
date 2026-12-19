//! The decision log: one global `audit.jsonl` in the config folder, `0600`, one JSON
//! object per line, size-capped with one rotated generation (`audit.jsonl.1`).
//!
//! A line has exactly these fields: `ts`, `agent`, `service`, `account`, `operation`,
//! `decision`, `reason`, plus `check: true` on a line written by `nexus.request_access`
//! (the field is absent otherwise). A `check` line means "this call would have been
//! allowed (or was refused) if asked"; nothing ran. It never holds call arguments, tokens or provider output, and the
//! text fields an agent controls are length-capped and kept to one line.

use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use time::OffsetDateTime;
use time::format_description::well_known::Rfc3339;

use crate::accounts::tidy;
use crate::fsutil::{create_private_dir_all, open_append_private};
use crate::policy::Verdict;

/// The default size at which the log rotates.
pub const DEFAULT_MAX_BYTES: u64 = 5 * 1024 * 1024;

const MAX_FIELD_CHARS: usize = 256;
const MAX_REASON_CHARS: usize = 512;

/// What the gateway records. The time is added when the line is written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuditRecord {
    pub agent: String,
    pub service: String,
    pub account: Option<String>,
    pub operation: String,
    pub decision: Verdict,
    pub reason: String,
    /// The line comes from `nexus.request_access`: nothing ran.
    pub check: bool,
}

/// A line as read back.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuditEntry {
    pub ts: String,
    pub agent: String,
    pub service: String,
    pub account: Option<String>,
    pub operation: String,
    pub decision: Verdict,
    pub reason: String,
    /// `true` for a line written by `nexus.request_access` (nothing ran). Older lines have
    /// no such field and read as `false`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub check: bool,
}

pub struct AuditLog {
    path: PathBuf,
    max_bytes: u64,
    /// Serialises the rotate-then-append step inside this process.
    write: Mutex<()>,
}

impl AuditLog {
    pub fn new(path: PathBuf, max_bytes: u64) -> Self {
        AuditLog {
            path,
            max_bytes,
            write: Mutex::new(()),
        }
    }

    fn rotated(&self) -> PathBuf {
        let mut name = self.path.clone().into_os_string();
        name.push(".1");
        PathBuf::from(name)
    }

    /// Append one record. The line is written with a single `write_all` to a file opened
    /// for appending. If the file would pass its cap it is first moved to `.1`, replacing
    /// the older generation.
    pub fn append(&self, record: &AuditRecord) -> io::Result<()> {
        let now = OffsetDateTime::now_utc();
        let now = now
            .replace_nanosecond(now.nanosecond() / 1_000_000 * 1_000_000)
            .unwrap_or(now);
        let entry = AuditEntry {
            ts: now.format(&Rfc3339).map_err(io::Error::other)?,
            agent: tidy(&record.agent, MAX_FIELD_CHARS),
            service: tidy(&record.service, MAX_FIELD_CHARS),
            account: record.account.as_deref().map(|a| tidy(a, MAX_FIELD_CHARS)),
            operation: tidy(&record.operation, MAX_FIELD_CHARS),
            decision: record.decision,
            reason: tidy(&record.reason, MAX_REASON_CHARS),
            check: record.check,
        };
        let mut line = serde_json::to_vec(&entry).map_err(io::Error::other)?;
        line.push(b'\n');

        let _guard = self
            .write
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(parent) = self
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty() && !p.exists())
        {
            create_private_dir_all(parent)?;
        }
        if let Ok(meta) = std::fs::metadata(&self.path)
            && meta.is_file()
            && meta.len() > 0
            && meta.len() + line.len() as u64 > self.max_bytes
        {
            let rotated = self.rotated();
            let _ = std::fs::remove_file(&rotated); // Windows will not rename over a file
            std::fs::rename(&self.path, &rotated)?;
        }
        open_append_private(&self.path)?.write_all(&line)
    }

    /// Every readable entry, oldest first: the rotated file, then the current one. Lines
    /// that do not parse, such as a tail cut off by a crash, are skipped.
    pub fn read_all(&self) -> Vec<AuditEntry> {
        let mut entries = Vec::new();
        for path in [self.rotated(), self.path.clone()] {
            let Ok(bytes) = std::fs::read(&path) else {
                continue;
            };
            let text = String::from_utf8_lossy(&bytes);
            entries.extend(
                text.lines()
                    .filter_map(|line| serde_json::from_str::<AuditEntry>(line).ok()),
            );
        }
        entries
    }

    /// The newest `limit` entries, oldest first.
    pub fn read_recent(&self, limit: usize) -> Vec<AuditEntry> {
        let mut entries = self.read_all();
        let skip = entries.len().saturating_sub(limit);
        entries.drain(..skip);
        entries
    }
}
