//! Classification and the allow/block decision, ported from `mcp/guard-policy.mjs` and
//! `mcp/providers.mjs` without the environment axis, the Guard overrides or the cost axis.

use nexus_core::catalog::{Catalog, GITHUB_READ_TOOLS, SUPABASE_READ_TOOLS, Service};
use nexus_core::policy::{
    Decision, Mode, OpClass, ToolInfo, ToolKind, Verdict, classify, decide, remote_tool_kind,
};
use serde_json::{Value, json};

fn service(id: &str) -> Service {
    Catalog::builtin().get(id).unwrap().clone()
}

fn remote(kind: ToolKind, mode: Mode) -> Decision {
    let tool = ToolInfo::new("t", kind);
    decide(&service("linear"), "work", "t", Some(&tool), mode)
}

// ---- classify (guard-policy.test.mjs) ---------------------------------------------------

/// Node: "low-risk read is auto-allowed (classify + central table)" (guard-policy) —
/// ADAPT: the central table is gone; only `classify` is kept.
#[test]
fn classify_recognises_reads() {
    assert_eq!(classify("list_tables"), OpClass::Read);
    assert_eq!(classify("get_logs"), OpClass::Read);
    assert_eq!(
        classify("  LIST_TABLES "),
        OpClass::Read,
        "trimmed and case-folded"
    );
}

/// Node: "unmapped operation requires approval (fail closed)" (guard-policy) — ADAPT:
/// unmapped is `Unknown`, and what it means for the decision is tested below.
#[test]
fn classify_leaves_the_unrecognised_unknown() {
    assert_eq!(classify("some_future_tool_xyz"), OpClass::Unknown);
    assert_eq!(classify(""), OpClass::Unknown);
    assert_eq!(classify("   "), OpClass::Unknown);
}

/// Node: "production destructive is blocked; writes map to write/destructive"
/// (guard-policy) — ADAPT: the production half is dropped with the environment axis.
#[test]
fn classify_separates_writes_destructive_and_sensitive() {
    assert_eq!(classify("apply_migration"), OpClass::Destructive);
    assert_eq!(classify("delete_branch"), OpClass::Destructive);
    assert_eq!(classify("execute_sql"), OpClass::Write);
    assert_eq!(classify("create_issue"), OpClass::Write);
    assert_eq!(
        classify("get_secret"),
        OpClass::Sensitive,
        "sensitive wins over a read prefix"
    );
    assert_eq!(classify("rotate_api_key"), OpClass::Sensitive);
}

/// Node: "VOCAB only exposes the four adapter terms" (guard-policy) — ADAPT: plus `unknown`.
#[test]
fn the_vocabulary_is_five_terms() {
    let mut labels: Vec<_> = OpClass::ALL.iter().map(|c| c.as_str()).collect();
    labels.sort_unstable();
    assert_eq!(
        labels,
        ["destructive", "read", "sensitive", "unknown", "write"]
    );
}

// ---- remote tool kinds (remote-service.test.mjs) ----------------------------------------------

fn kind_of(tool: Value) -> ToolKind {
    remote_tool_kind(&tool)
}

/// Node: "tool kinds: unlabelled means destructive, as the MCP default says"
/// (remote-service) — KEEP, with the string-valued hint added.
#[test]
fn an_unlabelled_tool_is_destructive() {
    assert_eq!(
        kind_of(json!({ "annotations": { "readOnlyHint": true } })),
        ToolKind::Read
    );
    assert_eq!(
        kind_of(json!({ "annotations": { "readOnlyHint": false, "destructiveHint": false } })),
        ToolKind::Write
    );
    assert_eq!(
        kind_of(json!({ "annotations": { "destructiveHint": false } })),
        ToolKind::Write
    );
    for tool in [
        json!({}),
        json!(null),
        json!({ "annotations": null }),
        json!({ "annotations": {} }),
        json!({ "annotations": { "readOnlyHint": false } }),
        json!({ "annotations": { "destructiveHint": true } }),
        json!({ "annotations": { "readOnlyHint": true, "destructiveHint": true } }),
        // Only JSON booleans count: a string is not a hint.
        json!({ "annotations": { "readOnlyHint": "true" } }),
        json!({ "annotations": { "destructiveHint": "false" } }),
        json!({ "annotations": { "readOnlyHint": 1 } }),
    ] {
        assert_eq!(kind_of(tool.clone()), ToolKind::Destructive, "{tool}");
    }
}

/// Node: NEW — a tool descriptor from `tools/list` becomes a `ToolInfo`.
#[test]
fn a_tool_descriptor_needs_a_name() {
    let tool = ToolInfo::from_json(
        &json!({ "name": "list_issues", "annotations": { "readOnlyHint": true } }),
    )
    .unwrap();
    assert_eq!(
        (tool.name.as_str(), tool.kind),
        ("list_issues", ToolKind::Read)
    );
    assert!(ToolInfo::from_json(&json!({ "annotations": { "readOnlyHint": true } })).is_none());
    assert!(ToolInfo::from_json(&json!({ "name": "" })).is_none());
    assert_eq!(
        ToolInfo::from_json(&json!({ "name": "x" })).unwrap().kind,
        ToolKind::Destructive
    );
}

// ---- decisions on remote services ------------------------------------------------------------

/// Node: "read-only rule: only a tool that says it is read-only goes through"
/// (remote-service) — ADAPT: approval_required becomes block.
#[test]
fn only_a_read_goes_through_in_read_only_mode() {
    assert_eq!(
        remote(ToolKind::Read, Mode::ReadOnly).verdict,
        Verdict::Allow
    );
    assert_eq!(
        remote(ToolKind::Write, Mode::ReadOnly).verdict,
        Verdict::Block
    );
    assert_eq!(
        remote(ToolKind::Destructive, Mode::ReadOnly).verdict,
        Verdict::Block
    );
}

#[test]
fn a_read_is_allowed_in_every_mode() {
    assert_eq!(
        remote(ToolKind::Read, Mode::SafeWrites).verdict,
        Verdict::Allow
    );
}

/// Node: "writes: off by default…" and "switched on for this binding, a safe write runs"
/// (remote-service) — ADAPT: the switch is the account mode.
#[test]
fn a_safe_write_needs_safe_writes_and_the_reason_says_so() {
    let off = remote(ToolKind::Write, Mode::ReadOnly);
    assert_eq!(off.verdict, Verdict::Block);
    assert!(
        off.reason.contains("work")
            && off.reason.contains("read-only")
            && off.reason.contains("safe-writes")
            && off.reason.contains("Nexus"),
        "{}",
        off.reason
    );
    let on = remote(ToolKind::Write, Mode::SafeWrites);
    assert_eq!(on.verdict, Verdict::Allow);
    assert!(on.reason.contains("write allowed"), "{}", on.reason);
    // The panel marks log lines by this prefix; no other allow starts with it.
    assert!(
        on.reason
            .starts_with(nexus_core::policy::SAFE_WRITES_ALLOWED_REASON)
    );
    let read = remote(ToolKind::Read, Mode::SafeWrites);
    assert!(
        !read
            .reason
            .starts_with(nexus_core::policy::SAFE_WRITES_ALLOWED_REASON)
    );
}

/// Node: "writes: switching them on never lets through destructive or unlabelled tools"
/// (remote-service) — ADAPT. Switching modes cannot help, so the reason must not say so.
#[test]
fn destructive_and_unlabelled_never_allow_and_do_not_suggest_a_switch() {
    for mode in [Mode::ReadOnly, Mode::SafeWrites] {
        let d = remote(ToolKind::Destructive, mode);
        assert_eq!(d.verdict, Verdict::Block);
        assert!(!d.reason.contains("safe-writes"), "{}", d.reason);
    }
}

/// Node: "remote service: an unknown tool is blocked" (remote-service) — KEEP.
#[test]
fn a_tool_missing_from_the_services_list_never_allows() {
    for mode in [Mode::ReadOnly, Mode::SafeWrites] {
        let d = decide(&service("linear"), "work", "no_such_tool", None, mode);
        assert_eq!(d.verdict, Verdict::Block);
        assert_eq!(d.class, OpClass::Unknown);
        assert!(!d.reason.contains("safe-writes"), "{}", d.reason);
    }
}

/// Node: "remote service: a provider with no service address stays fail-closed"
/// (remote-service) and "curated execute always requires approval, never silent allow"
/// (providers) — KEEP (approval_required becomes block).
#[test]
fn a_service_with_no_address_always_blocks() {
    let mut catalog = Catalog::builtin();
    catalog.add_custom("acme", "Acme", None).unwrap();
    let acme = catalog.get("acme").unwrap();
    let tool = ToolInfo::new("list_things", ToolKind::Read);
    for mode in [Mode::ReadOnly, Mode::SafeWrites] {
        let d = decide(acme, "main", "list_things", Some(&tool), mode);
        assert_eq!(d.verdict, Verdict::Block);
        assert!(d.reason.to_lowercase().contains("address"), "{}", d.reason);
    }
}

// ---- native allowlists (providers.test.mjs, github-native.test.mjs) ----------------------------------

/// Node: "github allowlist is read-only and enforced" (providers) — ADAPT: the plan's ten
/// Supabase tools plus the four account tools M2 added so an agent can find a project id.
#[test]
fn the_native_read_lists_are_fourteen_and_nineteen() {
    assert_eq!(SUPABASE_READ_TOOLS.len(), 14);
    assert_eq!(GITHUB_READ_TOOLS.len(), 19);
    assert!(
        GITHUB_READ_TOOLS.contains(&"get_file_contents")
            && GITHUB_READ_TOOLS.contains(&"search_repositories")
    );
    assert!(!GITHUB_READ_TOOLS.contains(&"create_issue"));
    assert!(
        SUPABASE_READ_TOOLS.contains(&"list_tables")
            && !SUPABASE_READ_TOOLS.contains(&"apply_migration")
    );
}

/// Node: NEW (M2) — with no `project_ref` pin, an agent finds a project id through the four
/// account-level read tools, in every mode.
#[test]
fn an_agent_can_find_a_supabase_project_id_in_any_mode() {
    let sb = service("supabase");
    for mode in [Mode::ReadOnly, Mode::SafeWrites] {
        for op in [
            "list_organizations",
            "get_organization",
            "list_projects",
            "get_project",
        ] {
            assert_eq!(
                decide(&sb, "main", op, None, mode).verdict,
                Verdict::Allow,
                "{op}"
            );
        }
    }
}

/// Node: "github execute: reads allow, writes block, unknown requires approval"
/// (providers), "unmapped operation requires approval via Guard (EXECUTE)"
/// (account-guard) and "edge: unmapped op needs approval; read allows; prod write blocks;
/// cost/escape ignored when Guard off" (edge-cases) — ADAPT: unknown blocks, the
/// production and cost parts are dropped. Safe-writes changes nothing for a native service.
#[test]
fn native_services_allow_only_their_list_in_every_mode() {
    for mode in [Mode::ReadOnly, Mode::SafeWrites] {
        let gh = service("github");
        assert_eq!(
            decide(&gh, "me", "get_file_contents", None, mode).verdict,
            Verdict::Allow
        );
        let sb = service("supabase");
        assert_eq!(
            decide(&sb, "main", "list_tables", None, mode).verdict,
            Verdict::Allow
        );
        for (svc, op) in [
            (&gh, "create_issue"),
            (&gh, "some_future_github_xyz"),
            (&sb, "apply_migration"),
            (&sb, "execute_sql"),
            (&sb, "create_project"),
            (&sb, "get_publishable_keys"),
        ] {
            let d = decide(svc, "x", op, None, mode);
            assert_eq!(d.verdict, Verdict::Block, "{op}");
            assert!(!d.reason.contains("safe-writes"), "{op}: {}", d.reason);
        }
    }
}

/// Node: NEW — `classify` is advice for the reason text, never a grant.
#[test]
fn a_name_that_looks_like_a_read_is_not_allowed_unless_listed() {
    assert_eq!(classify("get_publishable_keys"), OpClass::Read);
    let d = decide(
        &service("supabase"),
        "main",
        "get_publishable_keys",
        None,
        Mode::SafeWrites,
    );
    assert_eq!(d.verdict, Verdict::Block);
    // Names are matched exactly, not folded.
    assert_eq!(
        decide(
            &service("supabase"),
            "main",
            "List_Tables",
            None,
            Mode::ReadOnly
        )
        .verdict,
        Verdict::Block
    );
}

#[test]
fn verdicts_and_modes_have_stable_wire_names() {
    assert_eq!(serde_json::to_value(Verdict::Allow).unwrap(), "allow");
    assert_eq!(serde_json::to_value(Verdict::Block).unwrap(), "block");
    assert_eq!(serde_json::to_value(Mode::ReadOnly).unwrap(), "read-only");
    assert_eq!(
        serde_json::to_value(Mode::SafeWrites).unwrap(),
        "safe-writes"
    );
    assert_eq!(Mode::default(), Mode::ReadOnly);
}

/// Node: "registry tiers: supabase+github native, others self-added fail-closed"
/// (providers) — ADAPT: kinds come from the catalog.
#[test]
fn services_are_native_remote_or_without_an_address() {
    use nexus_core::catalog::ServiceKind;
    assert!(matches!(service("github").kind, ServiceKind::Native(_)));
    assert!(matches!(service("supabase").kind, ServiceKind::Native(_)));
    assert!(matches!(service("linear").kind, ServiceKind::Remote { .. }));
}
