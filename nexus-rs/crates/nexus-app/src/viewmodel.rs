//! What each screen shows, worked out from the [`Model`] with no widgets involved, so the
//! search, filters and counts are tested without a window.

use nexus_core::audit::AuditEntry;
use nexus_core::policy::Verdict;

use crate::agents::{AgentId, CallSummary, Connection, call_summary};
use crate::model::{Model, ServiceInfo};

/// Services matching the search box, those with accounts first, then by name.
pub fn visible_services(model: &Model) -> Vec<&ServiceInfo> {
    let query = model.service_search.trim().to_lowercase();
    let mut rows: Vec<&ServiceInfo> = model
        .services
        .iter()
        .filter(|s| {
            query.is_empty()
                || s.name.to_lowercase().contains(&query)
                || s.id.to_lowercase().contains(&query)
        })
        .collect();
    rows.sort_by_key(|s| {
        (
            model.accounts_of(&s.id).next().is_none(),
            s.name.to_lowercase(),
        )
    });
    rows
}

/// "1 account", "3 accounts", "No accounts".
pub fn account_count_text(count: usize) -> String {
    match count {
        0 => "No accounts".to_string(),
        1 => "1 account".to_string(),
        n => format!("{n} accounts"),
    }
}

/// One audit line as the Activity screen shows it, with its place in the loaded log.
pub struct ActivityRow<'a> {
    pub index: usize,
    pub entry: &'a AuditEntry,
}

/// Newest first, after the allow/block filter and the search. The search looks at every
/// text field, ignoring case.
pub fn visible_activity(model: &Model) -> Vec<ActivityRow<'_>> {
    let query = model.audit_search.trim().to_lowercase();
    model
        .audit
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, e)| model.audit_filter.matches(e.decision))
        .filter(|(_, e)| query.is_empty() || entry_text(e).contains(&query))
        .map(|(index, entry)| ActivityRow { index, entry })
        .collect()
}

fn entry_text(e: &AuditEntry) -> String {
    format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        e.ts,
        e.agent,
        e.service,
        e.account.as_deref().unwrap_or(""),
        e.operation,
        e.reason
    )
    .to_lowercase()
}

/// The muted line under an Activity row's operation: `agent · service / account · reason`.
/// The reason is as the log has it (the row clips it to one line; the detail shows it whole).
pub fn activity_subline(e: &AuditEntry) -> String {
    let who = match &e.account {
        Some(account) => format!("{} / {account}", e.service),
        None => e.service.clone(),
    };
    format!("{} · {who} · {}", e.agent, e.reason)
}

/// Whether this line is a write that went through only because its account is on
/// safe-writes (the "Writes on" chip). A check (an agent asking whether it may) ran nothing,
/// so it never counts. Display only: the policy made the decision, the reason says which.
pub fn allowed_by_safe_writes(e: &AuditEntry) -> bool {
    e.decision == Verdict::Allow
        && !e.check
        && e.reason
            .starts_with(nexus_core::policy::SAFE_WRITES_ALLOWED_REASON)
}

/// The chip on an agent card that opens the list of projects with their own `nexus` entry.
pub fn overrides_chip_text(count: usize) -> String {
    if count == 1 {
        "1 project uses its own nexus entry".to_string()
    } else {
        format!("{count} projects use their own nexus entry")
    }
}

/// `2026-12-18T14:03:22.123Z` as `2026-12-18 14:03:22` (the log is in UTC).
pub fn short_time(ts: &str) -> String {
    let trimmed: String = ts.chars().take(19).collect();
    trimmed.replace('T', " ")
}

pub struct AgentRow {
    pub id: AgentId,
    pub installed: bool,
    pub found: String,
    pub summary: CallSummary,
    pub connection: Connection,
}

pub fn agent_rows(model: &Model) -> Vec<AgentRow> {
    AgentId::ALL
        .iter()
        .map(|&id| {
            let detected = model.agents.iter().find(|a| a.id == id);
            AgentRow {
                id,
                installed: detected.is_some_and(|d| d.installed),
                found: detected.map_or_else(|| "checking…".to_string(), |d| d.found.clone()),
                summary: call_summary(&model.audit, id),
                connection: detected.map_or_else(Connection::unknown, |d| d.connection.clone()),
            }
        })
        .collect()
}

/// "Last call 2026-12-18 14:03:22 UTC" or "No calls yet".
pub fn call_text(summary: &CallSummary) -> String {
    match (&summary.last_ts, summary.calls) {
        (Some(ts), 1) => format!("1 call, at {} UTC", short_time(ts)),
        (Some(ts), n) => format!("{n} calls, the last at {} UTC", short_time(ts)),
        (None, _) => "No calls in the activity log yet".to_string(),
    }
}
