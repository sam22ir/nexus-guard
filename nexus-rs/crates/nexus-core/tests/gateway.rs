//! The plan's ten "write these first" behaviours, run through the gateway against a
//! fake provider and a fake secret store. Each test names the Node test it comes from
//! and whether it was KEPT as is or ADAPTED (re-keyed from workspace to account).

mod common;

use common::*;
use nexus_core::gateway::{Block, ExecuteRequest, Outcome};
use nexus_core::policy::{Mode, Verdict};
use serde_json::{Value, json};

fn blocked(outcome: &Outcome) -> &Block {
    match outcome {
        Outcome::Blocked(b) => b,
        other => panic!("expected a block, got {other:?}"),
    }
}

fn two_linear() -> Fixture {
    Fixture::new(&[
        seed("linear", "work", "tok-work"),
        seed("linear", "personal", "tok-personal"),
    ])
}

fn one_linear() -> Fixture {
    Fixture::new(&[seed("linear", "work", "tok-work")])
}

fn nothing_touched(f: &Fixture) {
    assert!(
        f.events.lock().unwrap().is_empty(),
        "no secret read, no connection, no call: {:?}",
        f.events.lock().unwrap()
    );
}

// ---- 1. resolution: unknown / ambiguous / none, all before any contact -------------

/// Node: "Not signed in, or a different service, never contacts anything"
/// (remote-service) — ADAPT: a service Nexus does not know.
#[test]
fn unknown_service_blocks_and_lists_the_choices() {
    let f = one_linear();
    let out = f
        .gateway
        .execute(&req("nope", None, "list_issues", json!({})));
    let reason = &blocked(&out).reason;
    assert!(reason.contains("nope"), "{reason}");
    assert!(
        reason.contains("linear"),
        "lists services that have an account: {reason}"
    );
    nothing_touched(&f);
}

/// Node: "cross-account REQUEST blocks before provider" (account-guard) and "edge:
/// REQUEST cross-account and cross-resource block before provider" (edge-cases) —
/// ADAPT: the account half; resources are no longer part of a call.
#[test]
fn unknown_account_blocks_and_lists_the_valid_labels() {
    let f = two_linear();
    let out = f
        .gateway
        .execute(&req("linear", Some("other"), "list_issues", json!({})));
    let reason = &blocked(&out).reason;
    assert!(
        reason.contains("work") && reason.contains("personal"),
        "{reason}"
    );
    nothing_touched(&f);
}

/// Node: "approval helpers scope by account+resource, never bare provider" (providers)
/// — ADAPT: several accounts and none named is ambiguous, and the bare service name
/// never selects one.
#[test]
fn ambiguous_account_blocks_when_none_is_named() {
    let f = two_linear();
    let out = f
        .gateway
        .execute(&req("linear", None, "list_issues", json!({})));
    let reason = &blocked(&out).reason;
    assert!(
        reason.contains("work") && reason.contains("personal"),
        "{reason}"
    );
    nothing_touched(&f);
    // Naming the service as the account does not pick one either.
    let out = f
        .gateway
        .execute(&req("linear", Some("linear"), "list_issues", json!({})));
    blocked(&out);
    nothing_touched(&f);
}

/// Node: "No manifest means no provider calls" (nexus-server) — ADAPT: no account yet.
#[test]
fn no_account_yet_tells_the_user_to_add_one_in_nexus() {
    let f = Fixture::new(&[]);
    let out = f
        .gateway
        .execute(&req("linear", None, "list_issues", json!({})));
    let reason = &blocked(&out).reason;
    assert!(
        reason.contains("open Nexus") && reason.contains("add"),
        "{reason}"
    );
    nothing_touched(&f);
}

/// Node: NEW (plan: with exactly one account the agent need not name it, but a wrong
/// name is still refused).
#[test]
fn a_single_account_is_used_unnamed_but_a_wrong_name_still_blocks() {
    let f = one_linear();
    assert!(matches!(
        f.gateway
            .execute(&req("linear", None, "list_issues", json!({}))),
        Outcome::Executed(_)
    ));
    f.events.lock().unwrap().clear();
    blocked(
        &f.gateway
            .execute(&req("linear", Some("personal"), "list_issues", json!({}))),
    );
    nothing_touched(&f);
}

/// Node: damaged manifest cases (edge-cases: "invalid JSON manifest is unresolved, no
/// provider contact") — ADAPT: a damaged account list.
#[test]
fn a_damaged_account_file_blocks_without_contact_and_is_left_untouched() {
    let f = one_linear();
    std::fs::write(f.paths.accounts(), "{ not json").unwrap();
    let out = f
        .gateway
        .execute(&req("linear", Some("work"), "list_issues", json!({})));
    assert!(blocked(&out).reason.to_lowercase().contains("account"));
    nothing_touched(&f);
    assert_eq!(
        std::fs::read_to_string(f.paths.accounts()).unwrap(),
        "{ not json",
        "never overwritten"
    );
}

// ---- 2. refused argument keys ----------------------------------------------------

/// Node: "edge: workspace-switch keys rejected (case variants) on nexus_execute" and
/// "…on supabase__ alias" (edge-cases) — ADAPT: only `connection_id` and
/// `workspace_path` are Nexus internals now.
#[test]
fn nexus_internal_argument_keys_are_refused_in_any_case() {
    let f = one_linear();
    for key in [
        "connection_id",
        "workspace_path",
        "CONNECTION_ID",
        "Workspace_Path",
        "connectionId",
        "workspacePath",
    ] {
        let out = f.gateway.execute(&req(
            "linear",
            Some("work"),
            "list_issues",
            json!({ key: "evil" }),
        ));
        let reason = &blocked(&out).reason;
        assert!(reason.contains("Nexus"), "{key}: {reason}");
    }
    nothing_touched(&f);
}

/// Node: "Caller cannot switch workspace through a tool argument" (nexus-server) —
/// ADAPT: `workspace_path` and `connection_id` at the top level of the tool call.
#[test]
fn nexus_internal_keys_are_refused_at_the_top_level_of_the_call() {
    for key in ["connection_id", "workspace_path", "Connection_Id"] {
        let call = json!({ "service": "linear", "account": "work", "operation": "list_issues", key: "evil" });
        let blocked = ExecuteRequest::from_tool_args("agent", &call).unwrap_err();
        assert!(blocked.reason.contains("Nexus"), "{key}");
    }
}

/// Node: "edge: workspace-switch keys rejected" listed `project_id`, `project_ref` as
/// refused — ADAPT (inverted): inside an account choosing a project is the agent's job.
#[test]
fn provider_arguments_like_project_id_pass_through_untouched() {
    let f = one_linear();
    let args = json!({ "project_id": "p1", "project_ref": "r1", "PROJECT_ID": "p2", "projectId": "p3", "team": "x" });
    let out = f
        .gateway
        .execute(&req("linear", Some("work"), "list_issues", args.clone()));
    assert!(matches!(out, Outcome::Executed(_)));
    match &calls(&f.events)[..] {
        [Event::Call { args: seen, .. }] => assert_eq!(seen, &args),
        other => panic!("{other:?}"),
    }
}

/// Node: NEW (plan: "Check … tool schemas"; Cloudflare scope args are `account_id` and
/// `accountId`) — a provider's own account argument must not be mistaken for ours.
#[test]
fn a_provider_account_id_argument_is_not_a_nexus_account_name() {
    let f = one_linear();
    let args = json!({ "account_id": "cf-123", "accountId": "cf-123" });
    assert!(matches!(
        f.gateway
            .execute(&req("linear", Some("work"), "list_issues", args)),
        Outcome::Executed(_)
    ));
}

// ---- 3. account named at the top level and inside arguments -----------------------

/// Node: "top-level and nested account checked separately (no masking either way)"
/// (account-guard), "cross-account EXECUTE arguments block before provider"
/// (account-guard) and "edge: EXECUTE cross-account and cross-resource block before
/// provider" (edge-cases) — ADAPT.
#[test]
fn account_is_checked_at_the_top_level_and_inside_arguments_separately() {
    let f = two_linear();
    let cases = [
        // top-level unknown, nested matching: still blocks
        (Some("other"), json!({ "account": "work" })),
        // top-level matching, nested pointing at another account: blocks
        (Some("work"), json!({ "account": "personal" })),
        // nested is not a name at all
        (Some("work"), json!({ "account": 7 })),
        // nested alone cannot select an account when there are two
        (None, json!({ "account": "work" })),
    ];
    for (top, arguments) in cases {
        let out = f
            .gateway
            .execute(&req("linear", top, "list_issues", arguments.clone()));
        blocked(&out);
        assert!(calls(&f.events).is_empty(), "{top:?} {arguments}");
    }
    nothing_touched(&f);
    // Both naming the same account, in any case, allows.
    let out = f.gateway.execute(&req(
        "linear",
        Some("Work"),
        "list_issues",
        json!({ "ACCOUNT": " work " }),
    ));
    assert!(matches!(out, Outcome::Executed(_)), "{out:?}");
    // The user's Nexus label is not forwarded to the provider.
    match &calls(&f.events)[..] {
        [Event::Call { args, .. }] => assert_eq!(args, &json!({})),
        other => panic!("{other:?}"),
    }
}

/// Node: "requested accountId/account_id aliases block cross-account REQUEST"
/// (account-guard) — ADAPT: the aliases apply to the top level only.
#[test]
fn top_level_account_aliases_select_the_account_and_must_agree() {
    for key in ["account", "accountId", "account_id"] {
        let call = json!({ "service": "linear", "operation": "list_issues", key: "personal" });
        let request = ExecuteRequest::from_tool_args("agent", &call).unwrap();
        assert_eq!(request.account.as_deref(), Some("personal"), "{key}");
    }
    let conflict = json!({ "service": "linear", "operation": "list_issues", "account": "work", "account_id": "personal" });
    assert!(ExecuteRequest::from_tool_args("agent", &conflict).is_err());
}

#[test]
fn arguments_that_are_not_an_object_block() {
    let f = one_linear();
    for arguments in [json!([1]), json!("x"), json!(3)] {
        blocked(
            &f.gateway
                .execute(&req("linear", Some("work"), "list_issues", arguments)),
        );
    }
    nothing_touched(&f);
}

// ---- 4. reads, writes, destructive, unknown ------------------------------------------

/// Node: "remote service: a read-only tool is forwarded with this binding's own token"
/// (remote-service) and "Notion §6 execute: forwards reads through Nexus, blocks writes
/// and project-switch args" (nexus-server) — ADAPT.
#[test]
fn a_read_is_forwarded_with_this_accounts_own_credential_and_nothing_leaks() {
    let f = two_linear();
    let args = json!({ "team": "x" });
    let out = f.gateway.execute(&req(
        "linear",
        Some("personal"),
        "list_issues",
        args.clone(),
    ));
    let Outcome::Executed(result) = out else {
        panic!("{out:?}")
    };
    assert_eq!(result["ok"], "list_issues");
    assert!(!result.to_string().contains("tok-personal"));
    let log = f.events.lock().unwrap().clone();
    let key = format!("account:linear:{}", f.id("linear", "personal"));
    assert_eq!(log[0], Event::SecretRead(key));
    assert!(matches!(&log[1], Event::ListTools { token, .. } if token == "tok-personal"));
    assert!(
        matches!(&log[2], Event::Call { token, args: seen, tool, .. } if token == "tok-personal" && seen == &args && tool == "list_issues")
    );
    assert!(!f.audit_text().contains("tok-personal"));
}

/// Node: "remote service: writes and unannotated tools need approval and never reach
/// the service" (remote-service) — ADAPT: approval_required becomes block.
#[test]
fn writes_and_unlabelled_tools_never_reach_the_provider() {
    let f = one_linear();
    for op in [
        "create_issue",
        "delete_issue",
        "contradiction",
        "add_comment",
    ] {
        let out = f
            .gateway
            .execute(&req("linear", Some("work"), op, json!({})));
        blocked(&out);
    }
    assert!(calls(&f.events).is_empty());
}

/// Node: "remote service: an unknown tool is blocked" (remote-service) — KEEP.
#[test]
fn a_tool_not_in_the_services_list_is_blocked() {
    let f = one_linear();
    let out = f
        .gateway
        .execute(&req("linear", Some("work"), "no_such_tool", json!({})));
    assert!(
        !blocked(&out).reason.contains("safe-writes"),
        "switching modes cannot help"
    );
    assert!(calls(&f.events).is_empty());
}

/// Node: "writes: off by default, so even a safe write is refused and not run"
/// (remote-service) — ADAPT.
#[test]
fn a_safe_write_is_refused_by_default_and_the_reason_says_how_to_allow_it() {
    let f = one_linear();
    let out = f.gateway.execute(&req(
        "linear",
        Some("work"),
        "add_comment",
        json!({ "body": "hi" }),
    ));
    let reason = &blocked(&out).reason;
    assert!(
        reason.contains("read-only") && reason.contains("safe-writes") && reason.contains("Nexus"),
        "{reason}"
    );
    assert!(calls(&f.events).is_empty());
}

/// Node: "writes: switched on for this binding, a safe write runs and is audited as
/// such" (remote-service) — ADAPT.
#[test]
fn with_safe_writes_on_a_safe_write_runs_and_is_audited_as_allowed() {
    let f = one_linear();
    f.set_mode("linear", "work", Mode::SafeWrites);
    let out = f.gateway.execute(&req(
        "linear",
        Some("work"),
        "add_comment",
        json!({ "body": "hi" }),
    ));
    assert!(matches!(out, Outcome::Executed(_)), "{out:?}");
    let lines = f.audit_lines();
    let last = lines.last().unwrap();
    assert_eq!(last["operation"], "add_comment");
    assert_eq!(last["decision"], "allow");
    assert!(last["reason"].as_str().unwrap().contains("write allowed"));
}

/// Node: "writes: switching them on never lets through destructive or unlabelled
/// tools" (remote-service) — ADAPT.
#[test]
fn safe_writes_never_lets_destructive_or_unlabelled_tools_through() {
    let f = one_linear();
    f.set_mode("linear", "work", Mode::SafeWrites);
    for op in [
        "create_issue",
        "delete_issue",
        "contradiction",
        "no_such_tool",
    ] {
        let out = f
            .gateway
            .execute(&req("linear", Some("work"), op, json!({})));
        assert!(
            !blocked(&out).reason.contains("safe-writes"),
            "{op}: switching cannot help"
        );
    }
    assert!(calls(&f.events).is_empty());
}

/// Node: "writes: a grant for another binding does not apply" (remote-service) — ADAPT.
#[test]
fn safe_writes_on_one_account_does_not_apply_to_another() {
    let f = two_linear();
    f.set_mode("linear", "personal", Mode::SafeWrites);
    blocked(
        &f.gateway
            .execute(&req("linear", Some("work"), "add_comment", json!({}))),
    );
    assert!(matches!(
        f.gateway
            .execute(&req("linear", Some("personal"), "add_comment", json!({}))),
        Outcome::Executed(_)
    ));
}

/// Plan: "the server already reads the account mode on every call" — NEW.
#[test]
fn the_mode_is_read_again_on_every_call() {
    let f = one_linear();
    let write = || {
        f.gateway
            .execute(&req("linear", Some("work"), "add_comment", json!({})))
    };
    blocked(&write());
    f.set_mode("linear", "work", Mode::SafeWrites);
    assert!(matches!(write(), Outcome::Executed(_)));
    f.set_mode("linear", "work", Mode::ReadOnly);
    blocked(&write());
}

/// Node: "write grants: read from the app's own file, and anything unclear means no"
/// (remote-service) — ADAPT at gateway level; the file-level cases are in accounts.rs.
#[test]
fn a_damaged_mode_file_means_read_only() {
    let f = one_linear();
    f.set_mode("linear", "work", Mode::SafeWrites);
    std::fs::write(f.paths.modes(), "<<<garbage").unwrap();
    blocked(
        &f.gateway
            .execute(&req("linear", Some("work"), "add_comment", json!({}))),
    );
    // Reads still work: only the writes went away.
    assert!(matches!(
        f.gateway
            .execute(&req("linear", Some("work"), "list_issues", json!({}))),
        Outcome::Executed(_)
    ));
}

/// Node: "write grants: the project folder cannot grant itself writes" (remote-service)
/// — ADAPT: nothing in the call itself can switch a mode on.
#[test]
fn nothing_in_the_call_can_grant_writes() {
    let f = one_linear();
    let args = json!({ "mode": "safe-writes", "allow_writes": true, "allowWrites": true, "writes": "allow" });
    blocked(
        &f.gateway
            .execute(&req("linear", Some("work"), "add_comment", args)),
    );
    assert!(calls(&f.events).is_empty());
}

// ---- 5. not signed in, no address, native services --------------------------------

/// Node: "remote service: not signed in, or a different service, never contacts
/// anything" (remote-service) — KEEP.
#[test]
fn an_account_that_is_not_signed_in_never_contacts_the_provider() {
    let f = Fixture::new(&[Seed {
        service: "linear",
        label: "work",
        token: None,
    }]);
    let out = f
        .gateway
        .execute(&req("linear", Some("work"), "list_issues", json!({})));
    assert!(blocked(&out).reason.contains("sign"), "{:?}", out);
    let log = f.events.lock().unwrap().clone();
    assert!(
        log.iter().all(|e| matches!(e, Event::SecretRead(_))),
        "{log:?}"
    );
}

/// Node: "remote service: a provider with no service address stays fail-closed",
/// "edge: curated passthrough stays approval_required, never forwards" (edge-cases) and
/// "Curated passthrough: a service with no address requires approval without provider
/// contact" (github-native) — ADAPT.
#[test]
fn a_service_with_no_address_blocks_and_is_never_contacted() {
    let mut catalog = nexus_core::catalog::Catalog::builtin();
    catalog.add_custom("acme", "Acme", None).unwrap();
    let f = Fixture::with_catalog(catalog, &[seed("acme", "main", "tok-acme")]);
    for operation in ["list_things", "anything"] {
        let out = f
            .gateway
            .execute(&req("acme", Some("main"), operation, json!({})));
        assert!(blocked(&out).reason.to_lowercase().contains("address"));
    }
    nothing_touched(&f);
}

/// Node: "GitHub native: cross-target and writes block before provider" (github-native),
/// "GitHub native: no proxy listing (paper) — forwards via nexus.execute with scoped
/// token" (github-native) and "Writes and unknown provider tools are blocked before
/// forwarding" (nexus-server) — ADAPT.
#[test]
fn native_services_allow_only_their_read_list_whatever_the_mode() {
    let f = Fixture::new(&[
        seed("github", "me", "tok-gh"),
        seed("supabase", "main", "tok-sb"),
    ]);
    f.set_mode("github", "me", Mode::SafeWrites);
    f.set_mode("supabase", "main", Mode::SafeWrites);
    assert!(matches!(
        f.gateway.execute(&req(
            "github",
            None,
            "get_file_contents",
            json!({ "owner": "o", "repo": "r" })
        )),
        Outcome::Executed(_)
    ));
    assert!(matches!(
        f.gateway.execute(&req(
            "supabase",
            None,
            "list_tables",
            json!({ "project_id": "p" })
        )),
        Outcome::Executed(_)
    ));
    let before = calls(&f.events).len();
    for (service, op) in [
        ("github", "create_issue"),
        ("github", "some_future_github_xyz"),
        ("supabase", "apply_migration"),
        ("supabase", "execute_sql"),
        ("supabase", "create_project"),
    ] {
        let reason = blocked(&f.gateway.execute(&req(service, None, op, json!({}))))
            .reason
            .clone();
        assert!(!reason.contains("safe-writes"), "{service}/{op}: {reason}");
    }
    assert_eq!(
        calls(&f.events).len(),
        before,
        "no blocked call reached a provider"
    );
    // Native reads need no tool listing.
    assert!(
        !f.events
            .lock()
            .unwrap()
            .iter()
            .any(|e| matches!(e, Event::ListTools { .. }))
    );
}

// ---- 6. audit ---------------------------------------------------------------------

/// Node: "edge: audit records never contain token/secret/password" and "Notion §3+§6
/// audit is secret-free and records allow/block" (edge-cases, nexus-server), and "audit
/// helper is secret-free and marks auto-approve audited without disconnect"
/// (guard-policy) — ADAPT.
#[test]
fn audit_lines_never_contain_a_credential_or_the_call_arguments() {
    let f = one_linear();
    let leaky = json!({ "token": "sk-edge-777", "secret": "sk-edge-777", "password": "pw-edge-888", "q": "select 1" });
    f.gateway
        .execute(&req("linear", Some("work"), "list_issues", leaky.clone()));
    f.gateway
        .execute(&req("linear", Some("work"), "delete_issue", leaky.clone()));
    f.gateway
        .execute(&req("linear", Some("work"), "add_comment", leaky.clone()));
    f.gateway
        .execute(&req("linear", Some("nope"), "list_issues", leaky.clone()));
    f.gateway.execute(&req("nope", None, "list_issues", leaky));
    let text = f.audit_text();
    let lowered = text.to_lowercase();
    for needle in [
        "sk-edge-777",
        "pw-edge-888",
        "tok-work",
        "select 1",
        "token",
        "secret",
        "password",
    ] {
        assert!(
            !lowered.contains(needle),
            "audit contains {needle:?}:\n{text}"
        );
    }
    let lines = f.audit_lines();
    assert_eq!(lines.len(), 5, "every decision is recorded, allow or block");
    for line in &lines {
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
        assert_eq!(line["agent"], "test-agent");
    }
    assert_eq!(lines[0]["decision"], "allow");
    assert_eq!(lines[1]["decision"], "block");
    assert_eq!(lines[3]["account"], "nope");
}

/// Plan: "Each call also writes its decision before the provider call, so a crash
/// cannot hide a write" — NEW.
#[test]
fn the_allow_is_in_the_audit_file_before_the_provider_is_called() {
    let f = one_linear();
    f.set_mode("linear", "work", Mode::SafeWrites);
    f.gateway.execute(&req(
        "linear",
        Some("work"),
        "add_comment",
        json!({ "body": "x" }),
    ));
    match &calls(&f.events)[..] {
        [Event::Call { audit_snapshot, .. }] => {
            assert!(
                audit_snapshot.contains("add_comment") && audit_snapshot.contains("\"allow\""),
                "{audit_snapshot}"
            );
        }
        other => panic!("{other:?}"),
    }
}

/// Plan: same sentence — NEW: if the allow cannot be written, the call does not run.
#[test]
fn if_the_allow_cannot_be_written_the_call_does_not_run() {
    let f = one_linear();
    std::fs::create_dir_all(f.paths.audit()).unwrap(); // the log path is a folder: appends fail
    let out = f
        .gateway
        .execute(&req("linear", Some("work"), "list_issues", json!({})));
    assert!(
        blocked(&out).reason.to_lowercase().contains("activity"),
        "{out:?}"
    );
    assert!(calls(&f.events).is_empty());
}

// ---- 7. two accounts never share a target ---------------------------------------------

/// Node: "Two simultaneous agents never share a Supabase target" (nexus-server) — ADAPT:
/// two accounts of one service, called at the same time from two threads.
#[test]
fn two_accounts_of_one_service_never_share_a_credential() {
    let f = two_linear();
    std::thread::scope(|s| {
        for _ in 0..8 {
            s.spawn(|| {
                f.gateway.execute(&req(
                    "linear",
                    Some("work"),
                    "list_issues",
                    json!({ "who": "work" }),
                ));
            });
            s.spawn(|| {
                f.gateway.execute(&req(
                    "linear",
                    Some("personal"),
                    "list_issues",
                    json!({ "who": "personal" }),
                ));
            });
        }
    });
    let all = calls(&f.events);
    assert_eq!(all.len(), 16);
    for event in all {
        let Event::Call { token, args, .. } = event else {
            unreachable!()
        };
        let who = args["who"].as_str().unwrap();
        assert_eq!(
            token,
            format!("tok-{who}"),
            "the call for {who} used another account's credential"
        );
    }
}

// ---- 8. provider failures -----------------------------------------------------------

/// Node: "Phase 1 revocation surfaces as execute decision (revoked:true, block), never
/// tool-list push" (nexus-server) — ADAPT (no refresh in M1; that is M3).
#[test]
fn an_auth_failure_from_the_provider_blocks_with_revoked_set() {
    let f = one_linear();
    *f.fail.lock().unwrap() = Some(Fail::Unauthorized);
    let out = f
        .gateway
        .execute(&req("linear", Some("work"), "list_issues", json!({})));
    let b = blocked(&out);
    assert!(b.revoked && b.reason.contains("sign in"), "{b:?}");
    let wire = serde_json::to_value(b).unwrap();
    assert_eq!(wire["decision"], "block");
    assert_eq!(wire["revoked"], true);
    assert!(wire["reason"].is_string());
}

/// Node: "Expired approval uses refresh hook once, else approval_required without
/// leaking secrets" (nexus-server) — ADAPT: a provider error never carries the credential.
#[test]
fn a_provider_error_never_carries_the_credential() {
    let f = one_linear();
    *f.fail.lock().unwrap() = Some(Fail::LeaksToken);
    let out = f
        .gateway
        .execute(&req("linear", Some("work"), "list_issues", json!({})));
    let Outcome::Failed(message) = out else {
        panic!("{out:?}")
    };
    assert!(!message.contains("tok-work"), "{message}");
}

// ---- 9. request_access ---------------------------------------------------------------

/// Node: "Notion §6 request_access: allow read, block write and cross-project target"
/// (nexus-server) — ADAPT: never calls the tool, never returns a credential.
#[test]
fn request_access_answers_allow_or_block_without_running_the_tool() {
    let f = one_linear();
    let read = f
        .gateway
        .request_access(&req("linear", Some("work"), "list_issues", json!({})));
    assert_eq!(read.verdict, Verdict::Allow);
    let write = f
        .gateway
        .request_access(&req("linear", Some("work"), "add_comment", json!({})));
    assert_eq!(write.verdict, Verdict::Block);
    let cross = f
        .gateway
        .request_access(&req("linear", Some("other"), "list_issues", json!({})));
    assert_eq!(cross.verdict, Verdict::Block);
    assert!(calls(&f.events).is_empty());
    assert!(!format!("{read:?}{write:?}{cross:?}").contains("tok-work"));
    let value: Value = serde_json::to_value(&read).unwrap();
    assert_eq!(value["decision"], "allow");
    assert_eq!(serde_json::to_value(&write).unwrap()["decision"], "block");
    // A plain block has no `revoked` field.
    let plain = serde_json::to_value(Block::new("no")).unwrap();
    assert_eq!(plain, json!({ "decision": "block", "reason": "no" }));
}

/// NEW (M5): a `request_access` line is written (so a probing agent shows up in Activity)
/// but marked `check: true`, so the log can tell "asked whether" from "ran". An `execute`
/// line carries no such field.
#[test]
fn request_access_lines_are_marked_as_checks_and_execute_lines_are_not() {
    let f = one_linear();
    f.gateway
        .request_access(&req("linear", Some("work"), "list_issues", json!({})));
    f.gateway
        .request_access(&req("linear", Some("work"), "add_comment", json!({})));
    let ran = f
        .gateway
        .execute(&req("linear", Some("work"), "list_issues", json!({})));
    assert!(matches!(ran, Outcome::Executed(_)));
    let lines = f.audit_lines();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(lines[0]["decision"], "allow");
    assert_eq!(lines[0]["check"], true, "an allowed check is marked");
    assert_eq!(lines[1]["decision"], "block");
    assert_eq!(lines[1]["check"], true, "a refused check is marked");
    assert_eq!(lines[2]["decision"], "allow");
    assert!(
        lines[2].get("check").is_none(),
        "a real call has no check field"
    );
    // Old lines (no field) still read back, as not a check.
    let entry: nexus_core::audit::AuditEntry = serde_json::from_value(lines[2].clone()).unwrap();
    assert!(!entry.check);
}

/// Node: NEW (found in review): `request_access` must not say allow for an account that
/// `execute` would refuse as not signed in, native services included.
#[test]
fn request_access_agrees_with_execute_about_a_missing_sign_in() {
    let f = Fixture::new(&[
        Seed {
            service: "github",
            label: "me",
            token: None,
        },
        Seed {
            service: "linear",
            label: "work",
            token: None,
        },
    ]);
    for (service, op) in [("github", "get_file_contents"), ("linear", "list_issues")] {
        let r = req(service, None, op, json!({}));
        assert_eq!(
            f.gateway.request_access(&r).verdict,
            Verdict::Block,
            "{service}"
        );
        assert!(
            matches!(f.gateway.execute(&r), Outcome::Blocked(_)),
            "{service}"
        );
    }
    assert!(calls(&f.events).is_empty());
}
