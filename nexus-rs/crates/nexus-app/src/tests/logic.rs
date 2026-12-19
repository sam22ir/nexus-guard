//! The model's rules, with no backend at all: messages in, effects and state out.

use nexus_auth::AuthError;
use nexus_core::accounts::Account;
use nexus_core::audit::AuditEntry;
use nexus_core::policy::{Mode, Verdict};

use crate::agents::{AgentId, Connection, DetectedAgent};
use crate::hidden::Hidden;
use crate::model::*;
use crate::prefs::{Prefs, ThemePref};
use crate::server::ServerStatus;
use crate::viewmodel::{short_time, visible_activity, visible_services};

const NOW: u64 = 1_000_000;

fn services() -> Vec<ServiceInfo> {
    let mk = |id: &str, name: &str, how, unavailable: Option<&str>| ServiceInfo {
        id: id.to_string(),
        name: name.to_string(),
        how,
        host: Some(format!("{id}.example.com")),
        unavailable: unavailable.map(str::to_string),
        custom: false,
    };
    vec![
        mk("supabase", "Supabase", SignInHow::Browser, None),
        mk("github", "GitHub", SignInHow::DeviceCode, None),
        mk("vercel", "Vercel", SignInHow::Browser, None),
        mk(
            "quiet",
            "Quiet Service",
            SignInHow::None,
            Some("It has no address."),
        ),
    ]
}

fn account(service: &str, label: &str, mode: Mode) -> Account {
    Account {
        id: format!("acc_{service}_{label}"),
        service: service.to_string(),
        label: label.to_string(),
        mode,
    }
}

fn model() -> Model {
    Model::new(
        "/home/test/.config/nexus-guard/v1".to_string(),
        services(),
        Prefs {
            first_run_done: true,
            ..Prefs::default()
        },
    )
}

fn model_with(accounts: Vec<Account>) -> Model {
    let mut m = model();
    update(&mut m, Msg::AccountsLoaded(Ok(accounts)), NOW);
    m
}

fn step(m: &mut Model, msg: Msg) -> Vec<Effect> {
    update(m, msg, NOW)
}

fn browser_info() -> AttemptInfo {
    AttemptInfo::Browser {
        url: Hidden::new("https://auth.example.com/authorize?state=SECRET-STATE"),
    }
}

/// Open the add dialog for `service`, type `label`, submit; return the begin request number.
fn start_add(m: &mut Model, service: &str, label: &str) -> u64 {
    step(
        m,
        Msg::OpenAdd {
            service_id: service.to_string(),
            existing: None,
        },
    );
    step(m, Msg::AddLabel(label.to_string()));
    let effects = step(m, Msg::AddSubmit);
    match effects.as_slice() {
        [Effect::BeginSignIn { req, .. }] => *req,
        other => panic!("expected one BeginSignIn, got {other:?}"),
    }
}

fn phase(m: &Model) -> AddPhase {
    m.add_dialog().expect("an add dialog is open").phase.clone()
}

fn error_text(m: &Model) -> String {
    m.add_dialog()
        .and_then(|a| a.error.clone())
        .unwrap_or_default()
}

// ---- add account ---------------------------------------------------------------------

#[test]
fn adding_an_account_through_the_browser_succeeds() {
    let mut m = model();
    let req = start_add(&mut m, "supabase", "  Work ");
    assert_eq!(phase(&m), AddPhase::Starting { req });
    assert_eq!(
        m.add_dialog().unwrap().label,
        "Work",
        "the label is trimmed"
    );

    let effects = update(
        &mut m,
        Msg::SignInBegun {
            req,
            result: Ok(browser_info()),
        },
        NOW,
    );
    assert_eq!(
        effects,
        vec![
            Effect::OpenUrl(Hidden::new(
                "https://auth.example.com/authorize?state=SECRET-STATE"
            )),
            Effect::WaitSignIn {
                req,
                label: "Work".to_string(),
                existing: false,
                deadline_secs: BROWSER_SIGN_IN_SECS,
            },
        ],
        "the app opens the link itself, then waits"
    );
    assert!(matches!(
        phase(&m),
        AddPhase::Waiting { deadline, .. } if deadline == NOW + BROWSER_SIGN_IN_SECS
    ));
    assert_eq!(m.seconds_left(NOW + 100), Some(BROWSER_SIGN_IN_SECS - 100));

    let saved = account("supabase", "Work", Mode::ReadOnly);
    let effects = step(
        &mut m,
        Msg::SignInFinished {
            req,
            result: Ok(saved),
        },
    );
    assert_eq!(effects, vec![Effect::LoadAccounts]);
    assert!(m.dialog.is_none(), "the dialog closes on success");
    assert_eq!(m.selected_service.as_deref(), Some("supabase"));
    let notice = m.notice.as_ref().expect("a notice");
    assert_eq!(notice.kind, NoticeKind::Info);
    assert!(
        notice.text.contains("Added Work to Supabase"),
        "{}",
        notice.text
    );
    assert!(
        notice.text.contains("read-only"),
        "new accounts start read-only"
    );
}

#[test]
fn adding_a_github_account_shows_the_code_and_opens_the_page() {
    let mut m = model();
    let req = start_add(&mut m, "github", "Alex");
    let effects = update(
        &mut m,
        Msg::SignInBegun {
            req,
            result: Ok(AttemptInfo::Device {
                user_code: Hidden::new("WDJB-MJHT"),
                verification_uri: "https://github.com/login/device".to_string(),
                expires_in_secs: 900,
            }),
        },
        NOW,
    );
    assert_eq!(effects.len(), 2);
    assert_eq!(
        effects[0],
        Effect::OpenUrl(Hidden::new("https://github.com/login/device"))
    );
    assert!(matches!(
        effects[1],
        Effect::WaitSignIn {
            deadline_secs: 900,
            ..
        }
    ));
    match phase(&m) {
        AddPhase::Waiting {
            flow: Flow::Device { user_code, uri },
            deadline,
            ..
        } => {
            assert_eq!(user_code.expose(), "WDJB-MJHT");
            assert_eq!(uri, "https://github.com/login/device");
            assert_eq!(deadline, NOW + 900, "the device code's own lifetime");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        step(&mut m, Msg::CopyCode),
        vec![Effect::Copy(Hidden::new("WDJB-MJHT"))]
    );
}

#[test]
fn the_label_is_checked_before_any_sign_in_starts() {
    let mut m = model_with(vec![account("supabase", "Work", Mode::ReadOnly)]);
    for (typed, expected) in [
        ("", "Give this account a name"),
        ("   ", "Give this account a name"),
        ("work", "already have a Supabase account called work"),
        ("WORK", "already have a Supabase account"),
        (&"x".repeat(65), "under 64 characters"),
        ("two\nlines", "line breaks"),
    ] {
        step(
            &mut m,
            Msg::OpenAdd {
                service_id: "supabase".to_string(),
                existing: None,
            },
        );
        step(&mut m, Msg::AddLabel(typed.to_string()));
        let effects = step(&mut m, Msg::AddSubmit);
        assert!(effects.is_empty(), "{typed:?} must not start a sign-in");
        assert!(
            error_text(&m).contains(expected),
            "{typed:?}: {}",
            error_text(&m)
        );
        assert_eq!(phase(&m), AddPhase::Form);
        step(&mut m, Msg::CloseDialog);
    }
    // The same name on another service is fine.
    let _ = start_add(&mut m, "vercel", "Work");
}

#[test]
fn typing_clears_the_error() {
    let mut m = model();
    step(
        &mut m,
        Msg::OpenAdd {
            service_id: "vercel".to_string(),
            existing: None,
        },
    );
    step(&mut m, Msg::AddSubmit);
    assert!(!error_text(&m).is_empty());
    step(&mut m, Msg::AddLabel("a".to_string()));
    assert!(error_text(&m).is_empty());
}

#[test]
fn a_service_with_no_address_has_no_add_dialog() {
    let mut m = model();
    let effects = step(
        &mut m,
        Msg::OpenAdd {
            service_id: "quiet".to_string(),
            existing: None,
        },
    );
    assert!(effects.is_empty());
    assert!(m.dialog.is_none());
    let notice = m.notice.unwrap();
    assert_eq!(notice.kind, NoticeKind::Error);
    assert_eq!(notice.text, "It has no address.");
}

#[test]
fn signing_in_again_keeps_the_name_and_skips_the_taken_check() {
    let mut m = model_with(vec![account("supabase", "Work", Mode::SafeWrites)]);
    step(
        &mut m,
        Msg::OpenAdd {
            service_id: "supabase".to_string(),
            existing: Some("Work".to_string()),
        },
    );
    assert!(m.add_dialog().unwrap().existing);
    step(&mut m, Msg::AddLabel("Renamed".to_string())); // ignored
    assert_eq!(m.add_dialog().unwrap().label, "Work");
    let effects = step(&mut m, Msg::AddSubmit);
    assert!(matches!(
        effects.as_slice(),
        [Effect::BeginSignIn { existing: true, label, .. }] if label == "Work"
    ));
}

// ---- cancel, deadline, failures ------------------------------------------------------

fn waiting(m: &mut Model, service: &str, label: &str) -> u64 {
    let req = start_add(m, service, label);
    update(
        m,
        Msg::SignInBegun {
            req,
            result: Ok(browser_info()),
        },
        NOW,
    );
    req
}

#[test]
fn cancel_while_waiting_stops_the_attempt_and_saves_nothing() {
    let mut m = model();
    let req = waiting(&mut m, "supabase", "Work");
    let effects = step(&mut m, Msg::CancelSignIn);
    assert_eq!(effects, vec![Effect::CancelSignIn { req }]);
    assert!(m.dialog.is_none());
    assert!(m.notice.as_ref().unwrap().text.contains("cancelled"));
    // The backend answers "cancelled": nothing more happens.
    let before = m.notice.clone();
    let effects = step(
        &mut m,
        Msg::SignInFinished {
            req,
            result: Err(SignInFailure {
                kind: FailureKind::Cancelled,
                message: "The sign-in was cancelled.".to_string(),
            }),
        },
    );
    assert!(effects.is_empty());
    assert_eq!(m.notice, before);
    assert!(m.accounts.is_empty());
}

#[test]
fn escape_cancels_a_waiting_sign_in_and_clicking_outside_does_not_exist_for_it() {
    let mut m = model();
    let req = waiting(&mut m, "supabase", "Work");
    assert_eq!(
        step(&mut m, Msg::Escape),
        vec![Effect::CancelSignIn { req }]
    );
    assert!(m.dialog.is_none());
}

#[test]
fn cancel_while_starting_drops_the_attempt_that_arrives_late() {
    let mut m = model();
    let req = start_add(&mut m, "supabase", "Work");
    assert_eq!(
        step(&mut m, Msg::CancelSignIn),
        vec![Effect::CancelSignIn { req }]
    );
    let late = step(
        &mut m,
        Msg::SignInBegun {
            req,
            result: Ok(browser_info()),
        },
    );
    assert_eq!(
        late,
        vec![Effect::CancelSignIn { req }],
        "the late attempt is dropped"
    );
    assert!(m.dialog.is_none(), "and must not reopen anything");
    let late_error = step(
        &mut m,
        Msg::SignInBegun {
            req,
            result: Err("discovery failed".to_string()),
        },
    );
    assert!(late_error.is_empty());
}

#[test]
fn a_late_result_from_a_cancelled_attempt_never_touches_the_next_one() {
    let mut m = model();
    let first = waiting(&mut m, "supabase", "Work");
    step(&mut m, Msg::CancelSignIn);
    let second = waiting(&mut m, "supabase", "Work");
    assert_ne!(first, second);

    // The first attempt reports a failure after the second began: ignored.
    step(
        &mut m,
        Msg::SignInFinished {
            req: first,
            result: Err(SignInFailure {
                kind: FailureKind::Other,
                message: "old failure".to_string(),
            }),
        },
    );
    assert!(matches!(phase(&m), AddPhase::Waiting { req, .. } if req == second));
    assert_eq!(error_text(&m), "");

    // The first attempt had in fact finished and saved before it saw the cancel: the
    // account is real, so it is shown, but the second dialog stays open.
    let effects = step(
        &mut m,
        Msg::SignInFinished {
            req: first,
            result: Ok(account("supabase", "Work", Mode::ReadOnly)),
        },
    );
    assert_eq!(effects, vec![Effect::LoadAccounts]);
    assert!(matches!(phase(&m), AddPhase::Waiting { req, .. } if req == second));
}

#[test]
fn the_deadline_ends_a_wait_that_never_reports() {
    let mut m = model();
    let req = waiting(&mut m, "supabase", "Work");
    let deadline = NOW + BROWSER_SIGN_IN_SECS;
    assert!(update(&mut m, Msg::Tick, deadline).is_empty(), "not yet");
    assert!(update(&mut m, Msg::Tick, deadline + DEADLINE_GRACE_SECS - 1).is_empty());
    let effects = update(&mut m, Msg::Tick, deadline + DEADLINE_GRACE_SECS);
    assert_eq!(effects, vec![Effect::CancelSignIn { req }]);
    assert_eq!(phase(&m), AddPhase::Form);
    assert_eq!(error_text(&m), "The sign-in took too long. Start again.");
    assert!(!m.is_waiting());
    // The backend's own timeout arrives afterwards and is ignored.
    assert!(
        step(
            &mut m,
            Msg::SignInFinished {
                req,
                result: Err(SignInFailure {
                    kind: FailureKind::TimedOut,
                    message: "x".to_string()
                })
            }
        )
        .is_empty()
    );
    assert_eq!(error_text(&m), "The sign-in took too long. Start again.");
}

#[test]
fn a_timeout_from_the_backend_returns_to_the_form_with_its_message() {
    let mut m = model();
    let req = waiting(&mut m, "supabase", "Work");
    step(
        &mut m,
        Msg::SignInFinished {
            req,
            result: Err(SignInFailure {
                kind: FailureKind::TimedOut,
                message: AuthError::TimedOut.to_string(),
            }),
        },
    );
    assert_eq!(phase(&m), AddPhase::Form);
    assert_eq!(error_text(&m), "The sign-in took too long. Start again.");
}

#[test]
fn sign_in_failures_show_the_providers_fixed_sentence_and_allow_a_retry() {
    for error in [
        AuthError::Declined,
        AuthError::Network("Could not reach Supabase.".to_string()),
        AuthError::Refused(
            "Supabase's sign-in is on another host, so Nexus refused it.".to_string(),
        ),
        AuthError::Store("The system keychain is unavailable.".to_string()),
    ] {
        let mut m = model();
        let req = waiting(&mut m, "supabase", "Work");
        step(
            &mut m,
            Msg::SignInFinished {
                req,
                result: Err(SignInFailure {
                    kind: FailureKind::Other,
                    message: error.to_string(),
                }),
            },
        );
        assert_eq!(phase(&m), AddPhase::Form, "back to the form");
        assert_eq!(error_text(&m), error.to_string());
        assert_eq!(m.add_dialog().unwrap().label, "Work", "the name is kept");
        // Try again: a fresh request number.
        let again = step(&mut m, Msg::AddSubmit);
        assert!(matches!(again.as_slice(), [Effect::BeginSignIn { req: r, .. }] if *r != req));
    }
}

#[test]
fn a_failure_to_begin_goes_back_to_the_form() {
    let mut m = model();
    let req = start_add(&mut m, "supabase", "Work");
    step(
        &mut m,
        Msg::SignInBegun {
            req,
            result: Err("You already have a Supabase account called Work.".to_string()),
        },
    );
    assert_eq!(phase(&m), AddPhase::Form);
    assert!(error_text(&m).contains("already have"));
}

#[test]
fn copy_link_only_copies_while_a_browser_sign_in_waits() {
    let mut m = model();
    assert!(step(&mut m, Msg::CopyLink).is_empty());
    waiting(&mut m, "supabase", "Work");
    let effects = step(&mut m, Msg::CopyLink);
    assert_eq!(
        effects,
        vec![Effect::Copy(Hidden::new(
            "https://auth.example.com/authorize?state=SECRET-STATE"
        ))]
    );
    assert!(m.notice.as_ref().unwrap().text.contains("link copied"));
    assert_eq!(
        step(&mut m, Msg::OpenLinkAgain),
        vec![Effect::OpenUrl(Hidden::new(
            "https://auth.example.com/authorize?state=SECRET-STATE"
        ))]
    );
}

#[test]
fn nothing_secret_shows_in_debug_output() {
    let msg = Msg::SignInBegun {
        req: 1,
        result: Ok(browser_info()),
    };
    let effect = Effect::OpenUrl(Hidden::new("https://x/?state=SECRET-STATE"));
    let code = Msg::SignInBegun {
        req: 2,
        result: Ok(AttemptInfo::Device {
            user_code: Hidden::new("ABCD-1234"),
            verification_uri: "https://github.com/login/device".to_string(),
            expires_in_secs: 900,
        }),
    };
    let token = Msg::ServerLoaded(ServerStatus::Running {
        port: 20000,
        token: Hidden::new("0123456789abcdef0123456789abcdef"),
    });
    let text = format!("{msg:?} {effect:?} {code:?} {token:?}");
    for secret in ["SECRET-STATE", "ABCD-1234", "0123456789abcdef"] {
        assert!(!text.contains(secret), "{secret} leaked: {text}");
    }
}

#[test]
fn the_screens_cannot_be_switched_during_a_sign_in() {
    let mut m = model();
    waiting(&mut m, "supabase", "Work");
    assert!(step(&mut m, Msg::Navigate(Screen::Activity)).is_empty());
    assert_eq!(m.screen, Screen::Services);
    assert!(m.add_dialog().is_some());
}

// ---- remove --------------------------------------------------------------------------

#[test]
fn removing_an_account_needs_a_confirmation() {
    let mut m = model_with(vec![
        account("supabase", "Work", Mode::ReadOnly),
        account("supabase", "Personal", Mode::ReadOnly),
    ]);
    let effects = step(
        &mut m,
        Msg::AskRemove {
            service: "supabase".to_string(),
            label: "Work".to_string(),
        },
    );
    assert!(effects.is_empty(), "asking removes nothing");
    assert_eq!(m.accounts.len(), 2);
    assert!(matches!(
        &m.dialog,
        Some(Dialog::ConfirmRemove { service_name, label, .. })
            if service_name == "Supabase" && label == "Work"
    ));

    // Cancel: nothing happens.
    assert!(step(&mut m, Msg::CloseDialog).is_empty());
    assert!(m.dialog.is_none());
    assert!(
        step(&mut m, Msg::ConfirmRemove).is_empty(),
        "no dialog, no removal"
    );

    step(
        &mut m,
        Msg::AskRemove {
            service: "supabase".to_string(),
            label: "Work".to_string(),
        },
    );
    let effects = step(&mut m, Msg::ConfirmRemove);
    assert_eq!(
        effects,
        vec![Effect::RemoveAccount {
            service: "supabase".to_string(),
            label: "Work".to_string()
        }]
    );
    assert!(m.dialog.is_none());

    step(
        &mut m,
        Msg::Removed {
            service: "supabase".to_string(),
            label: "Work".to_string(),
            result: Ok(Revocation::Settled(RevokeResult::Revoked)),
        },
    );
    assert_eq!(m.accounts.len(), 1);
    assert_eq!(m.accounts[0].label, "Personal");
    assert!(m.notice.as_ref().unwrap().text.contains("keychain"));
}

#[test]
fn a_failed_removal_keeps_the_account_and_says_why() {
    let mut m = model_with(vec![account("supabase", "Work", Mode::ReadOnly)]);
    let effects = step(
        &mut m,
        Msg::Removed {
            service: "supabase".to_string(),
            label: "Work".to_string(),
            result: Err("The system keychain is unavailable.".to_string()),
        },
    );
    assert_eq!(effects, vec![Effect::LoadAccounts]);
    assert_eq!(m.accounts.len(), 1);
    let notice = m.notice.unwrap();
    assert_eq!(notice.kind, NoticeKind::Error);
    assert!(notice.text.contains("keychain is unavailable"));
}

// ---- mode ----------------------------------------------------------------------------

#[test]
fn the_mode_toggle_asks_for_the_other_mode_and_updates_on_success() {
    let mut m = model_with(vec![account("supabase", "Work", Mode::ReadOnly)]);
    let toggle = || Msg::ToggleMode {
        service: "supabase".to_string(),
        label: "work".to_string(), // any case
    };
    let effects = step(&mut m, toggle());
    assert_eq!(
        effects,
        vec![Effect::SetMode {
            service: "supabase".to_string(),
            label: "Work".to_string(),
            mode: Mode::SafeWrites
        }]
    );
    assert_eq!(
        m.accounts[0].mode,
        Mode::ReadOnly,
        "not changed until saved"
    );
    step(
        &mut m,
        Msg::ModeChanged {
            service: "supabase".to_string(),
            label: "Work".to_string(),
            mode: Mode::SafeWrites,
            result: Ok(()),
        },
    );
    assert_eq!(m.accounts[0].mode, Mode::SafeWrites);
    let back = step(&mut m, toggle());
    assert!(matches!(
        back.as_slice(),
        [Effect::SetMode {
            mode: Mode::ReadOnly,
            ..
        }]
    ));
}

#[test]
fn a_mode_that_could_not_be_saved_is_reloaded_and_reported() {
    let mut m = model_with(vec![account("supabase", "Work", Mode::ReadOnly)]);
    let effects = step(
        &mut m,
        Msg::ModeChanged {
            service: "supabase".to_string(),
            label: "Work".to_string(),
            mode: Mode::SafeWrites,
            result: Err("disk full".to_string()),
        },
    );
    assert_eq!(effects, vec![Effect::LoadAccounts]);
    assert_eq!(m.accounts[0].mode, Mode::ReadOnly);
    assert!(m.notice.unwrap().text.contains("disk full"));
}

// ---- search, filter, activity --------------------------------------------------------

fn entry(
    ts: &str,
    agent: &str,
    service: &str,
    op: &str,
    decision: Verdict,
    reason: &str,
) -> AuditEntry {
    AuditEntry {
        ts: ts.to_string(),
        agent: agent.to_string(),
        service: service.to_string(),
        account: Some("Work".to_string()),
        operation: op.to_string(),
        decision,
        reason: reason.to_string(),
        check: false,
    }
}

fn model_with_audit() -> Model {
    let mut m = model();
    step(
        &mut m,
        Msg::AuditLoaded(vec![
            entry(
                "2026-12-18T10:00:00.000Z",
                "claude-code",
                "supabase",
                "list_projects",
                Verdict::Allow,
                "a read",
            ),
            entry(
                "2026-12-18T10:05:00.000Z",
                "codex-mcp-client",
                "github",
                "create_issue",
                Verdict::Block,
                "Not on the READ list",
            ),
            entry(
                "2026-12-18T10:10:00.000Z",
                "opencode",
                "vercel",
                "create_deployment",
                Verdict::Block,
                "This account is read-only.",
            ),
            entry(
                "2026-12-18T10:15:00.000Z",
                "claude-code",
                "vercel",
                "list_deployments",
                Verdict::Allow,
                "a read",
            ),
        ]),
    );
    m
}

#[test]
fn activity_is_newest_first_and_filters_by_decision() {
    let mut m = model_with_audit();
    let ops = |m: &Model| -> Vec<String> {
        visible_activity(m)
            .iter()
            .map(|r| r.entry.operation.clone())
            .collect()
    };
    assert_eq!(
        ops(&m),
        [
            "list_deployments",
            "create_deployment",
            "create_issue",
            "list_projects"
        ]
    );
    step(&mut m, Msg::SetAuditFilter(AuditFilter::Blocked));
    assert_eq!(ops(&m), ["create_deployment", "create_issue"]);
    step(&mut m, Msg::SetAuditFilter(AuditFilter::Allowed));
    assert_eq!(ops(&m), ["list_deployments", "list_projects"]);
    step(&mut m, Msg::SetAuditFilter(AuditFilter::All));
    assert_eq!(ops(&m).len(), 4);
}

#[test]
fn activity_search_looks_at_every_field_ignoring_case() {
    let mut m = model_with_audit();
    let count = |m: &Model| visible_activity(m).len();
    step(&mut m, Msg::AuditSearch("CODEX".to_string()));
    assert_eq!(count(&m), 1, "agent");
    step(&mut m, Msg::AuditSearch("vercel".to_string()));
    assert_eq!(count(&m), 2, "service");
    step(&mut m, Msg::AuditSearch("read list".to_string()));
    assert_eq!(count(&m), 1, "reason, ignoring case");
    step(&mut m, Msg::AuditSearch("read-list".to_string()));
    assert_eq!(
        count(&m),
        0,
        "the search text is one phrase, not separate words"
    );
    step(&mut m, Msg::AuditSearch("2026-12-18t10:10".to_string()));
    assert_eq!(count(&m), 1, "time");
    // Filter and search combine.
    step(&mut m, Msg::AuditSearch("vercel".to_string()));
    step(&mut m, Msg::SetAuditFilter(AuditFilter::Allowed));
    assert_eq!(count(&m), 1);
    step(&mut m, Msg::AuditSearch("   ".to_string()));
    assert_eq!(count(&m), 2, "blank search means no search");
}

#[test]
fn selecting_a_line_shows_it_and_changes_to_the_view_clear_it() {
    let mut m = model_with_audit();
    step(&mut m, Msg::SelectAudit(Some(1)));
    assert_eq!(m.selected_audit, Some(1));
    step(&mut m, Msg::SelectAudit(Some(99)));
    assert_eq!(m.selected_audit, None, "out of range selects nothing");
    step(&mut m, Msg::SelectAudit(Some(2)));
    step(&mut m, Msg::SetAuditFilter(AuditFilter::Blocked));
    assert_eq!(m.selected_audit, None);
    step(&mut m, Msg::SelectAudit(Some(2)));
    step(&mut m, Msg::Escape);
    assert_eq!(m.selected_audit, None, "Escape closes the detail");
    // A refresh replaces the lines and drops the selection.
    step(&mut m, Msg::SelectAudit(Some(0)));
    step(&mut m, Msg::AuditLoaded(Vec::new()));
    assert_eq!(m.selected_audit, None);
    assert!(m.audit.is_empty());
}

#[test]
fn refresh_reloads_what_the_screen_shows() {
    let mut m = model();
    step(&mut m, Msg::Navigate(Screen::Activity));
    assert_eq!(step(&mut m, Msg::Refresh), vec![Effect::LoadAudit]);
    step(&mut m, Msg::Navigate(Screen::Services));
    assert_eq!(
        step(&mut m, Msg::Refresh),
        vec![Effect::LoadServices, Effect::LoadAccounts]
    );
    assert_eq!(
        step(&mut m, Msg::Navigate(Screen::Agents)),
        vec![
            Effect::LoadServer,
            Effect::LoadService,
            Effect::LoadAgents,
            Effect::LoadAudit
        ]
    );
}

#[test]
fn only_the_newest_lines_are_kept() {
    let mut m = model();
    let many: Vec<AuditEntry> = (0..AUDIT_LIMIT + 5)
        .map(|i| {
            entry(
                &format!("2026-12-18T10:00:{:02}.000Z", i % 60),
                "a",
                "s",
                &format!("op{i}"),
                Verdict::Allow,
                "r",
            )
        })
        .collect();
    step(&mut m, Msg::AuditLoaded(many));
    assert_eq!(m.audit.len(), AUDIT_LIMIT);
    assert_eq!(m.audit[0].operation, "op5");
}

#[test]
fn the_service_list_filters_by_name_and_puts_used_services_first() {
    let mut m = model_with(vec![account("vercel", "A", Mode::ReadOnly)]);
    let names =
        |m: &Model| -> Vec<String> { visible_services(m).iter().map(|s| s.name.clone()).collect() };
    assert_eq!(names(&m), ["Vercel", "GitHub", "Quiet Service", "Supabase"]);
    step(&mut m, Msg::ServiceSearch("SUPA".to_string()));
    assert_eq!(names(&m), ["Supabase"]);
    step(&mut m, Msg::ServiceSearch("zzz".to_string()));
    assert!(names(&m).is_empty());
    step(&mut m, Msg::SelectService("github".to_string()));
    assert_eq!(m.selected_service.as_deref(), Some("github"));
    step(&mut m, Msg::SelectService("nothing".to_string()));
    assert_eq!(
        m.selected_service.as_deref(),
        Some("github"),
        "unknown ids are ignored"
    );
}

#[test]
fn timestamps_are_shown_to_the_second() {
    assert_eq!(
        short_time("2026-12-18T14:03:22.123Z"),
        "2026-12-18 14:03:22"
    );
    assert_eq!(short_time("short"), "short");
}

// ---- reset ---------------------------------------------------------------------------

#[test]
fn reset_asks_first_then_clears_everything_on_screen() {
    let mut m = model_with(vec![account("supabase", "Work", Mode::ReadOnly)]);
    step(&mut m, Msg::SetTheme(ThemePref::Dark));
    let mut audit = model_with_audit().audit;
    step(&mut m, Msg::AuditLoaded(std::mem::take(&mut audit)));
    step(&mut m, Msg::Navigate(Screen::Settings));

    assert!(step(&mut m, Msg::AskReset).is_empty());
    assert!(matches!(m.dialog, Some(Dialog::ConfirmReset)));
    assert!(
        step(&mut m, Msg::CloseDialog).is_empty(),
        "cancel resets nothing"
    );
    assert!(m.dialog.is_none());
    assert!(
        step(&mut m, Msg::ConfirmReset).is_empty(),
        "no dialog, no reset"
    );

    step(&mut m, Msg::AskReset);
    assert_eq!(step(&mut m, Msg::ConfirmReset), vec![Effect::Reset]);
    assert!(m.dialog.is_none());

    let effects = step(
        &mut m,
        Msg::ResetDone(Ok(ResetReport {
            accounts_removed: 1,
        })),
    );
    assert_eq!(
        effects,
        vec![
            Effect::LoadServices,
            Effect::LoadAccounts,
            Effect::LoadServer
        ]
    );
    assert!(m.accounts.is_empty());
    assert!(m.audit.is_empty());
    assert_eq!(m.prefs, Prefs::default());
    assert_eq!(m.screen, Screen::FirstRun, "start over");
    assert!(m.notice.unwrap().text.contains("1 account removed"));
}

#[test]
fn a_reset_that_stops_reloads_and_reports() {
    let mut m = model_with(vec![account("supabase", "Work", Mode::ReadOnly)]);
    let effects = step(
        &mut m,
        Msg::ResetDone(Err("The system keychain is unavailable.".to_string())),
    );
    assert_eq!(effects, vec![Effect::LoadAccounts, Effect::LoadAudit]);
    assert_eq!(m.accounts.len(), 1, "nothing is cleared on screen");
    assert_eq!(m.notice.unwrap().kind, NoticeKind::Error);
}

// ---- settings, first run, agents -----------------------------------------------------

#[test]
fn choosing_a_theme_saves_it() {
    let mut m = model();
    let effects = step(&mut m, Msg::SetTheme(ThemePref::Dark));
    assert_eq!(m.prefs.theme, ThemePref::Dark);
    assert_eq!(
        effects,
        vec![Effect::SavePrefs(Prefs {
            theme: ThemePref::Dark,
            first_run_done: true
        })]
    );
}

#[test]
fn the_config_path_can_be_copied() {
    let mut m = model();
    assert_eq!(
        step(&mut m, Msg::CopyConfigPath),
        vec![Effect::Copy(Hidden::new(
            "/home/test/.config/nexus-guard/v1"
        ))]
    );
}

#[test]
fn first_run_starts_the_welcome_screen_until_finished() {
    let mut m = Model::new("/x".to_string(), services(), Prefs::default());
    assert_eq!(m.screen, Screen::FirstRun);
    step(&mut m, Msg::FirstRunToggleAgent(AgentId::Codex));
    step(&mut m, Msg::FirstRunToggleAgent(AgentId::Cursor));
    step(&mut m, Msg::FirstRunToggleAgent(AgentId::Codex));
    assert_eq!(
        m.first_run_agents.iter().copied().collect::<Vec<_>>(),
        [AgentId::Cursor]
    );
    // No accounts yet: the first load keeps the welcome screen.
    step(&mut m, Msg::AccountsLoaded(Ok(Vec::new())));
    assert_eq!(m.screen, Screen::FirstRun);
    let effects = step(&mut m, Msg::FirstRunFinish);
    assert_eq!(m.screen, Screen::Services);
    assert!(m.prefs.first_run_done);
    assert!(
        matches!(effects.as_slice(), [Effect::SavePrefs(p), Effect::LoadAccounts] if p.first_run_done)
    );
}

#[test]
fn someone_with_accounts_skips_the_welcome_screen() {
    let mut m = Model::new("/x".to_string(), services(), Prefs::default());
    let effects = step(
        &mut m,
        Msg::AccountsLoaded(Ok(vec![account("supabase", "Work", Mode::ReadOnly)])),
    );
    assert_eq!(m.screen, Screen::Services);
    assert!(matches!(effects.as_slice(), [Effect::SavePrefs(p)] if p.first_run_done));
}

#[test]
fn adding_the_first_account_does_not_pull_the_user_off_the_welcome_screen() {
    let mut m = Model::new("/x".to_string(), services(), Prefs::default());
    step(&mut m, Msg::AccountsLoaded(Ok(Vec::new())));
    step(
        &mut m,
        Msg::AccountsLoaded(Ok(vec![account("supabase", "Work", Mode::ReadOnly)])),
    );
    assert_eq!(
        m.screen,
        Screen::FirstRun,
        "only the first load may skip it"
    );
}

#[test]
fn a_damaged_account_list_is_reported_not_hidden() {
    let mut m = model();
    step(
        &mut m,
        Msg::AccountsLoaded(Err("accounts.json is not valid".to_string())),
    );
    assert_eq!(
        m.accounts_error.as_deref(),
        Some("accounts.json is not valid")
    );
    step(&mut m, Msg::AccountsLoaded(Ok(Vec::new())));
    assert_eq!(m.accounts_error, None);
}

fn running_model() -> Model {
    let mut m = model();
    step(
        &mut m,
        Msg::ServerLoaded(ServerStatus::Running {
            port: 20123,
            token: Hidden::new("aaaabbbbccccddddeeeeffff00001111aaaabbbbccccddddeeeeffff00001111"),
        }),
    );
    step(
        &mut m,
        Msg::AgentsLoaded(vec![DetectedAgent {
            id: AgentId::ClaudeCode,
            installed: true,
            found: "x".to_string(),
            connection: Connection::unknown(),
        }]),
    );
    m
}

#[test]
fn the_connect_snippet_on_screen_has_no_token_and_the_copy_has_it() {
    let mut m = running_model();
    let token = m.server.token().unwrap().expose().to_string();
    for agent in AgentId::ALL {
        let shown = shown_snippet(&m, agent).expect("the server is running");
        assert!(!shown.body.contains(&token), "{agent:?} shows the token");
        assert!(shown.body.contains("http://127.0.0.1:20123/mcp"));
        assert!(shown.body.contains("<access token>"));
        assert!(
            !shown.body.contains("claude mcp add"),
            "no command line with a token"
        );

        let effects = step(&mut m, Msg::CopySnippet(agent));
        let [Effect::Copy(text)] = effects.as_slice() else {
            panic!("{effects:?}");
        };
        assert!(
            text.expose().contains(&format!("Bearer {token}")),
            "{agent:?}"
        );
        assert!(!text.expose().contains("<access token>"));
    }
}

#[test]
fn with_no_server_there_is_nothing_to_copy() {
    let mut m = model();
    assert!(step(&mut m, Msg::CopySnippet(AgentId::Codex)).is_empty());
    assert_eq!(m.notice.as_ref().unwrap().kind, NoticeKind::Error);
    assert!(step(&mut m, Msg::CopyToken).is_empty());
    assert!(shown_snippet(&m, AgentId::Codex).is_none());
}

#[test]
fn polling_the_server_only_happens_where_its_status_is_shown() {
    let mut m = model();
    assert!(step(&mut m, Msg::PollServer).is_empty());
    step(&mut m, Msg::Navigate(Screen::Agents));
    assert_eq!(
        step(&mut m, Msg::PollServer),
        vec![Effect::LoadServer, Effect::LoadService]
    );
}

#[test]
fn notices_go_away_when_dismissed_or_when_the_screen_changes() {
    let mut m = model();
    step(
        &mut m,
        Msg::LinkFailed("Could not open the browser.".to_string()),
    );
    assert!(m.notice.is_some());
    step(&mut m, Msg::DismissNotice);
    assert!(m.notice.is_none());
    step(&mut m, Msg::LinkFailed("again".to_string()));
    step(&mut m, Msg::Navigate(Screen::Settings));
    assert!(m.notice.is_none());
}

#[test]
fn the_detail_panel_follows_the_top_of_the_list() {
    // Services with accounts are listed first, so that is where the panel starts.
    let mut m = model_with(vec![account("vercel", "Client A", Mode::ReadOnly)]);
    assert_eq!(m.selected_service.as_deref(), Some("vercel"));
    // A search that filters the selected service out moves the panel to the first match.
    step(&mut m, Msg::ServiceSearch("git".to_string()));
    assert_eq!(m.selected_service.as_deref(), Some("github"));
    // A search with no match leaves it alone rather than showing nothing wrong.
    step(&mut m, Msg::ServiceSearch("zzz".to_string()));
    assert_eq!(m.selected_service.as_deref(), Some("github"));
    // Picking a row sticks, and clearing the search does not undo it.
    step(&mut m, Msg::ServiceSearch(String::new()));
    step(&mut m, Msg::SelectService("supabase".to_string()));
    step(&mut m, Msg::ServiceSearch("sup".to_string()));
    assert_eq!(m.selected_service.as_deref(), Some("supabase"));
}

#[test]
fn leaving_the_welcome_screen_also_starts_on_the_top_row() {
    let mut m = Model::new("/home/test/x".to_string(), services(), Prefs::default());
    let effects = update(
        &mut m,
        Msg::AccountsLoaded(Ok(vec![account("vercel", "Client A", Mode::ReadOnly)])),
        NOW,
    );
    assert_eq!(m.screen, Screen::Services);
    assert!(matches!(effects.as_slice(), [Effect::SavePrefs(_)]));
    assert_eq!(m.selected_service.as_deref(), Some("vercel"));
}

fn change(kind: ChangeKind, backup: Option<&str>, project_entries: usize) -> AgentChange {
    AgentChange {
        kind,
        file: "/home/test/.claude.json".to_string(),
        backup: backup.map(str::to_string),
        project_entries,
        project_folders: Vec::new(),
    }
}

#[test]
fn connecting_needs_a_running_server_and_asks_before_replacing_another_entry() {
    let mut m = model();
    assert!(step(&mut m, Msg::ConnectAgent(AgentId::ClaudeCode)).is_empty());
    assert_eq!(m.notice.as_ref().unwrap().kind, NoticeKind::Error);
    assert!(
        !m.notice
            .as_ref()
            .unwrap()
            .text
            .to_lowercase()
            .contains("terminal")
    );

    let mut m = running_model();
    assert_eq!(
        step(&mut m, Msg::ConnectAgent(AgentId::ClaudeCode)),
        vec![Effect::ConnectAgents {
            agents: vec![AgentId::ClaudeCode],
            replace: false
        }]
    );
    m.agents[0].connection = Connection {
        file: "/home/test/.claude.json".to_string(),
        state: crate::agents::ConnState::Elsewhere {
            what: "http://127.0.0.1:3939/mcp".to_string(),
        },
        project_entries: 0,
        project_folders: Vec::new(),
    };
    assert!(step(&mut m, Msg::ConnectAgent(AgentId::ClaudeCode)).is_empty());
    assert!(matches!(m.dialog, Some(Dialog::ConfirmReplace { .. })));
    assert_eq!(
        step(&mut m, Msg::ConfirmReplace),
        vec![Effect::ConnectAgents {
            agents: vec![AgentId::ClaudeCode],
            replace: true
        }]
    );
    assert!(m.dialog.is_none());
    assert!(
        step(&mut m, Msg::ConfirmReplace).is_empty(),
        "with no dialog open there is nothing to confirm"
    );

    m.agents[0].connection.state = crate::agents::ConnState::CannotEdit {
        why: "its file has comments".to_string(),
    };
    assert!(step(&mut m, Msg::ConnectAgent(AgentId::ClaudeCode)).is_empty());
    assert!(m.notice.as_ref().unwrap().text.contains("comments"));
}

#[test]
fn the_notice_after_connecting_says_what_changed_and_where_the_backup_is() {
    let notice = agents_notice(&[
        AgentReport {
            agent: AgentId::ClaudeCode,
            result: Ok(change(
                ChangeKind::Replaced,
                Some("/home/test/.claude.json.bak"),
                2,
            )),
        },
        AgentReport {
            agent: AgentId::Codex,
            result: Err(AgentFailure::NeedsReplace {
                what: "http://127.0.0.1:3939/mcp".to_string(),
            }),
        },
    ]);
    assert_eq!(
        notice.kind,
        NoticeKind::Error,
        "one failure makes it an error"
    );
    assert!(notice.text.contains("Connected Claude Code"));
    assert!(notice.text.contains("/home/test/.claude.json.bak"));
    assert!(
        notice
            .text
            .contains("2 projects have their own nexus entry")
    );
    assert!(notice.text.contains("takes priority"));
    assert!(
        notice
            .text
            .contains("Codex: it already has a server named nexus")
    );

    let ok = agents_notice(&[AgentReport {
        agent: AgentId::ClaudeCode,
        result: Ok(change(ChangeKind::Removed, None, 0)),
    }]);
    assert_eq!(ok.kind, NoticeKind::Info);
    assert!(ok.text.contains("Disconnected Claude Code"));
    let same = agents_notice(&[AgentReport {
        agent: AgentId::ClaudeCode,
        result: Ok(change(ChangeKind::Unchanged, None, 0)),
    }]);
    assert!(same.text.contains("already"));
    assert!(
        !same.text.contains("Settings file"),
        "nothing changed, nothing to point at"
    );
}

#[test]
fn the_service_buttons_ignore_a_second_click_and_report_both_outcomes() {
    use crate::service::ServiceState;
    let mut m = model();
    assert_eq!(
        step(&mut m, Msg::ServiceDo(ServiceAction::SetUp)),
        vec![Effect::Service(ServiceAction::SetUp)]
    );
    assert!(step(&mut m, Msg::ServiceDo(ServiceAction::Stop)).is_empty());
    assert_eq!(m.service_busy, Some(ServiceAction::SetUp));

    let report = ServiceReport {
        state: ServiceState::Registered {
            running: true,
            up_to_date: true,
        },
        server_up: false,
    };
    let effects = step(
        &mut m,
        Msg::ServiceDone {
            action: ServiceAction::SetUp,
            result: Ok(report),
        },
    );
    assert!(effects.contains(&Effect::LoadServer));
    assert_eq!(m.service_busy, None);
    assert!(m.notice.as_ref().unwrap().text.contains("not answered yet"));

    step(&mut m, Msg::ServiceDo(ServiceAction::Stop));
    step(
        &mut m,
        Msg::ServiceDone {
            action: ServiceAction::Stop,
            result: Err("systemd said no".to_string()),
        },
    );
    assert_eq!(m.notice.as_ref().unwrap().kind, NoticeKind::Error);
    assert_eq!(m.service_busy, None);
}

#[test]
fn finishing_first_run_without_a_server_says_the_ticked_agents_were_not_connected() {
    let mut m = model();
    step(&mut m, Msg::FirstRunToggleAgent(AgentId::Codex));
    let effects = step(&mut m, Msg::FirstRunFinish);
    assert!(
        !effects
            .iter()
            .any(|e| matches!(e, Effect::ConnectAgents { .. }))
    );
    let text = &m.notice.as_ref().unwrap().text;
    assert!(text.contains("not connected") && !text.to_lowercase().contains("terminal"));
}

// ---- the Activity line, the chips ----------------------------------------------------

#[test]
fn the_activity_subline_is_agent_service_account_reason() {
    let e = entry(
        "2026-12-18T10:00:00.000Z",
        "claude-code",
        "supabase",
        "list_tables",
        Verdict::Allow,
        "read-only tool",
    );
    assert_eq!(
        crate::viewmodel::activity_subline(&e),
        "claude-code · supabase / Work · read-only tool"
    );
    let mut none = e.clone();
    none.account = None;
    assert_eq!(
        crate::viewmodel::activity_subline(&none),
        "claude-code · supabase · read-only tool"
    );
}

#[test]
fn only_a_real_write_let_through_by_safe_writes_counts_as_writes_on() {
    use crate::viewmodel::allowed_by_safe_writes as writes_on;
    let reason = "write allowed: account 'Work' is set to safe-writes";
    let allowed = entry(
        "t",
        "a",
        "supabase",
        "apply_migration",
        Verdict::Allow,
        reason,
    );
    assert!(writes_on(&allowed));
    let mut blocked = allowed.clone();
    blocked.decision = Verdict::Block;
    assert!(!writes_on(&blocked));
    let mut check = allowed.clone();
    check.check = true;
    assert!(!writes_on(&check), "a check ran nothing");
    let read = entry(
        "t",
        "a",
        "supabase",
        "list_tables",
        Verdict::Allow,
        "read-only tool",
    );
    assert!(!writes_on(&read));
}

#[test]
fn the_override_chip_has_a_singular_and_a_plural() {
    assert_eq!(
        crate::viewmodel::overrides_chip_text(1),
        "1 project uses its own nexus entry"
    );
    assert_eq!(
        crate::viewmodel::overrides_chip_text(4),
        "4 projects use their own nexus entry"
    );
}

#[test]
fn the_override_list_opens_and_closes_in_the_model() {
    let mut m = model();
    assert!(m.overrides_open.is_empty());
    step(&mut m, Msg::ToggleOverrides(AgentId::Codex));
    assert!(m.overrides_open.contains(&AgentId::Codex));
    step(&mut m, Msg::ToggleOverrides(AgentId::Codex));
    assert!(m.overrides_open.is_empty());
}
