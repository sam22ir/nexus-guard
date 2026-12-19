//! The real widgets, drawn and driven by `iced_test`'s headless simulator: clicks and
//! keystrokes go through iced's own event handling and come out as messages.

use iced::keyboard::key::Named;
use iced::{Point, Theme, mouse};
use iced_test::{Simulator, selector, simulator};
use nexus_core::accounts::Account;
use nexus_core::audit::AuditEntry;
use nexus_core::policy::{Mode, Verdict};

use crate::agents::{AgentId, Connection, DetectedAgent};
use crate::hidden::Hidden;
use crate::model::*;
use crate::prefs::Prefs;
use crate::server::ServerStatus;
use crate::service::ServiceState;
use crate::ui::style;
use crate::ui::view::{self, ADD_LABEL_ID, SERVICE_NAME_ID, SERVICE_URL_ID};

const NOW: u64 = 1_800_000_000;

fn service(id: &str, name: &str, how: SignInHow) -> ServiceInfo {
    ServiceInfo {
        id: id.to_string(),
        name: name.to_string(),
        how,
        host: Some(format!("{id}.example.com")),
        unavailable: None,
        custom: false,
    }
}

fn model() -> Model {
    let mut m = Model::new(
        "/home/test/.config/nexus-guard/v1".to_string(),
        vec![
            service("supabase", "Supabase", SignInHow::Browser),
            service("github", "GitHub", SignInHow::DeviceCode),
            service("vercel", "Vercel", SignInHow::Browser),
        ],
        Prefs {
            first_run_done: true,
            ..Prefs::default()
        },
    );
    update(
        &mut m,
        Msg::AccountsLoaded(Ok(vec![Account {
            id: "acc_1".to_string(),
            service: "supabase".to_string(),
            label: "Work".to_string(),
            mode: Mode::ReadOnly,
        }])),
        NOW,
    );
    m
}

fn drawn(m: &Model) -> Simulator<'_, Msg> {
    simulator(view::app(m, NOW))
}

fn messages(sim: Simulator<'_, Msg>) -> Vec<Msg> {
    sim.into_messages().collect()
}

/// Type `text` into the box with this id, one key at a time, applying each resulting message
/// to the model and redrawing, as the running app does.
fn type_into(m: &mut Model, id: &'static str, text: &str) {
    for ch in text.chars() {
        let mut sim = drawn(m);
        sim.click(selector::id(id)).expect("the input is on screen");
        sim.typewrite(&ch.to_string());
        let produced = messages(sim);
        assert!(!produced.is_empty(), "typing {ch:?} produced no message");
        for msg in produced {
            update(m, msg, NOW);
        }
    }
}

#[test]
fn typing_in_the_search_box_filters_the_list() {
    let mut m = model();
    type_into(&mut m, "service-search", "git");
    assert_eq!(m.service_search, "git");
    let names: Vec<_> = crate::viewmodel::visible_services(&m)
        .iter()
        .map(|s| s.name.clone())
        .collect();
    assert_eq!(names, ["GitHub"]);
    // And the drawn list matches: Supabase's row is gone, GitHub's is there.
    let mut sim = drawn(&m);
    assert!(sim.find("GitHub").is_ok());
    assert!(sim.find("Vercel").is_err());
}

#[test]
fn clicking_a_service_selects_it() {
    let m = model();
    let mut sim = drawn(&m);
    sim.click("GitHub").unwrap();
    let produced = messages(sim);
    assert!(matches!(produced.as_slice(), [Msg::SelectService(id)] if id == "github"));
}

#[test]
fn the_account_buttons_send_their_messages() {
    let m = model();
    for (label, check) in [
        ("Add account", 0),
        ("Remove", 1),
        ("Sign in again", 2),
        ("Safe writes", 3),
    ] {
        let mut sim = drawn(&m);
        if label == "Safe writes" {
            // The switch is a toggler; its container carries the id.
            sim.click(selector::id(view::mode_toggle_id("supabase", "Work")))
                .expect("the switch is on screen");
        } else {
            sim.click(label)
                .unwrap_or_else(|_| panic!("{label} is on screen"));
        }
        let produced = messages(sim);
        let ok = match (check, produced.as_slice()) {
            (
                0,
                [
                    Msg::OpenAdd {
                        service_id,
                        existing: None,
                    },
                ],
            ) => service_id == "supabase",
            (1, [Msg::AskRemove { service, label }]) => service == "supabase" && label == "Work",
            (
                2,
                [
                    Msg::OpenAdd {
                        existing: Some(l), ..
                    },
                ],
            ) => l == "Work",
            (3, [Msg::ToggleMode { service, label }]) => service == "supabase" && label == "Work",
            _ => false,
        };
        assert!(ok, "{label}: {produced:?}");
    }
}

#[test]
fn the_account_name_box_takes_text_and_enter_submits() {
    let mut m = model();
    update(
        &mut m,
        Msg::OpenAdd {
            service_id: "vercel".to_string(),
            existing: None,
        },
        NOW,
    );
    type_into(&mut m, ADD_LABEL_ID, "Side project");
    assert_eq!(m.add_dialog().unwrap().label, "Side project");

    let mut sim = drawn(&m);
    sim.click(selector::id(ADD_LABEL_ID)).unwrap();
    sim.tap_key(Named::Enter);
    assert!(matches!(messages(sim).as_slice(), [Msg::AddSubmit]));

    let mut sim = drawn(&m);
    sim.click("Continue in browser").unwrap();
    assert!(matches!(messages(sim).as_slice(), [Msg::AddSubmit]));
}

#[test]
fn the_add_service_boxes_take_text_and_enter_submits() {
    let mut m = model();
    // The button is on the Services screen.
    let mut sim = drawn(&m);
    sim.click("Add a service").unwrap();
    assert!(matches!(messages(sim).as_slice(), [Msg::OpenAddService]));

    update(&mut m, Msg::OpenAddService, NOW);
    type_into(&mut m, SERVICE_NAME_ID, "Acme");
    type_into(&mut m, SERVICE_URL_ID, "https://a.io");
    match &m.dialog {
        Some(Dialog::AddService(form)) => {
            assert_eq!(form.name, "Acme");
            assert_eq!(form.url, "https://a.io");
        }
        other => panic!("{other:?}"),
    }
    let mut sim = drawn(&m);
    sim.click(selector::id(SERVICE_URL_ID)).unwrap();
    sim.tap_key(Named::Enter);
    assert!(matches!(messages(sim).as_slice(), [Msg::AddServiceSubmit]));
    let mut sim = drawn(&m);
    sim.click("Add service").unwrap();
    assert!(matches!(messages(sim).as_slice(), [Msg::AddServiceSubmit]));
}

#[test]
fn the_remove_service_question_names_the_service_and_its_accounts() {
    let mut m = model();
    m.dialog = Some(Dialog::ConfirmRemoveService {
        id: "acme".to_string(),
        name: "Acme".to_string(),
        accounts: 2,
    });
    let mut sim = drawn(&m);
    assert!(sim.find("Remove Acme?").is_ok());
    sim.click("Remove service").unwrap();
    assert!(matches!(
        messages(sim).as_slice(),
        [Msg::ConfirmRemoveService]
    ));
    let mut sim = drawn(&m);
    sim.click("Cancel").unwrap();
    assert!(matches!(messages(sim).as_slice(), [Msg::CloseDialog]));
}

#[test]
fn only_an_added_service_offers_remove_and_a_busy_form_cannot_be_typed_into() {
    let mut m = model();
    update(&mut m, Msg::SelectService("vercel".to_string()), NOW);
    {
        let mut sim = drawn(&m);
        assert!(sim.find("Remove this service").is_err());
    }

    m.services.push(ServiceInfo {
        custom: true,
        ..service("acme", "Acme", SignInHow::Browser)
    });
    update(&mut m, Msg::SelectService("acme".to_string()), NOW);
    let mut sim = drawn(&m);
    sim.click("Remove this service").unwrap();
    assert!(matches!(
        messages(sim).as_slice(),
        [Msg::AskRemoveService(id)] if id == "acme"
    ));

    update(&mut m, Msg::OpenAddService, NOW);
    update(&mut m, Msg::ServiceNameInput("Acme".to_string()), NOW);
    update(
        &mut m,
        Msg::ServiceUrlInput("https://a.io".to_string()),
        NOW,
    );
    update(&mut m, Msg::AddServiceSubmit, NOW);
    update(&mut m, Msg::ServiceNameInput("changed".to_string()), NOW);
    match &m.dialog {
        Some(Dialog::AddService(form)) => {
            assert!(form.busy);
            assert_eq!(form.name, "Acme", "no typing while it waits");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn the_waiting_dialogs_offer_copy_and_cancel() {
    let mut m = model();
    update(
        &mut m,
        Msg::OpenAdd {
            service_id: "supabase".to_string(),
            existing: None,
        },
        NOW,
    );
    update(&mut m, Msg::AddLabel("Staging".to_string()), NOW);
    let effects = update(&mut m, Msg::AddSubmit, NOW);
    let Effect::BeginSignIn { req, .. } = effects[0] else {
        panic!()
    };
    update(
        &mut m,
        Msg::SignInBegun {
            req,
            result: Ok(AttemptInfo::Browser {
                url: Hidden::new("https://auth.example.com/?state=abc"),
            }),
        },
        NOW,
    );
    for (button, expected) in [
        ("Copy link", "CopyLink"),
        ("Open again", "OpenLinkAgain"),
        ("Cancel", "CancelSignIn"),
    ] {
        let mut sim = drawn(&m);
        sim.click(button)
            .unwrap_or_else(|_| panic!("{button} is on screen"));
        let produced = messages(sim);
        assert_eq!(format!("{produced:?}"), format!("[{expected}]"));
    }
    // The link itself is never drawn.
    let mut sim = drawn(&m);
    assert!(sim.find("https://auth.example.com/?state=abc").is_err());
    assert!(sim.find("Gives up in 5:00").is_ok(), "the countdown shows");
}

#[test]
fn the_device_code_is_drawn_and_copyable() {
    let mut m = model();
    update(
        &mut m,
        Msg::OpenAdd {
            service_id: "github".to_string(),
            existing: None,
        },
        NOW,
    );
    update(&mut m, Msg::AddLabel("Alex".to_string()), NOW);
    let effects = update(&mut m, Msg::AddSubmit, NOW);
    let Effect::BeginSignIn { req, .. } = effects[0] else {
        panic!()
    };
    update(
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
    let mut sim = drawn(&m);
    assert!(sim.find("WDJB-MJHT").is_ok());
    sim.click("Copy code").unwrap();
    assert!(matches!(messages(sim).as_slice(), [Msg::CopyCode]));
}

#[test]
fn the_confirm_dialogs_have_cancel_and_confirm() {
    let mut m = model();
    update(
        &mut m,
        Msg::AskRemove {
            service: "supabase".to_string(),
            label: "Work".to_string(),
        },
        NOW,
    );
    let mut sim = drawn(&m);
    assert!(sim.find("Remove Work from Supabase?").is_ok());
    sim.click("Remove account").unwrap();
    assert!(matches!(messages(sim).as_slice(), [Msg::ConfirmRemove]));
    let mut sim = drawn(&m);
    sim.click("Cancel").unwrap();
    assert!(matches!(messages(sim).as_slice(), [Msg::CloseDialog]));

    update(&mut m, Msg::CloseDialog, NOW);
    update(&mut m, Msg::Navigate(Screen::Settings), NOW);
    update(&mut m, Msg::AskReset, NOW);
    let mut sim = drawn(&m);
    assert!(sim.find("Reset Nexus?").is_ok());
    assert!(
        sim.find("• the activity log").is_ok(),
        "the dialog lists what is removed"
    );
    sim.click("Reset Nexus").unwrap();
    assert!(matches!(messages(sim).as_slice(), [Msg::ConfirmReset]));
}

fn long_log(n: usize) -> Vec<AuditEntry> {
    (0..n)
        .map(|i| AuditEntry {
            ts: format!("2026-12-18T10:{:02}:{:02}.000Z", i / 60 % 60, i % 60),
            agent: "claude-code".to_string(),
            service: "supabase".to_string(),
            account: Some("Work".to_string()),
            operation: format!("operation_number_{i}"),
            decision: if i % 3 == 0 { Verdict::Block } else { Verdict::Allow },
            reason: format!("Reason number {i}: this is a long explanation of why the call was decided the way it was, so it needs the whole width of the detail box to be read in full."),
            check: false,
        })
        .collect()
}

#[test]
fn the_activity_screen_filters_searches_and_shows_the_full_reason() {
    let mut m = model();
    update(&mut m, Msg::Navigate(Screen::Activity), NOW);
    update(&mut m, Msg::AuditLoaded(long_log(40)), NOW);

    let mut sim = drawn(&m);
    sim.click("Blocked").unwrap();
    assert!(matches!(
        messages(sim).as_slice(),
        [Msg::SetAuditFilter(AuditFilter::Blocked)]
    ));

    type_into(&mut m, "activity-search", "number_39");
    assert_eq!(m.audit_search, "number_39");
    assert_eq!(crate::viewmodel::visible_activity(&m).len(), 1);

    // Select the row; the whole reason is then on screen.
    update(&mut m, Msg::AuditSearch(String::new()), NOW);
    let mut sim = drawn(&m);
    sim.click("operation_number_39").unwrap();
    let produced = messages(sim);
    let Some(Msg::SelectAudit(Some(index))) = produced.first().cloned() else {
        panic!("{produced:?}")
    };
    update(&mut m, Msg::SelectAudit(Some(index)), NOW);
    let reason = m.audit[index].reason.clone();
    let mut sim = drawn(&m);
    assert!(
        sim.find(reason.as_str()).is_ok(),
        "the full reason is drawn"
    );
}

#[test]
fn the_activity_operation_column_does_not_wrap() {
    // The spike wrapped long operation names onto a second line. A row's height must not
    // depend on how long the operation is.
    let mut m = model();
    update(&mut m, Msg::Navigate(Screen::Activity), NOW);
    let mut entries = long_log(2);
    entries[1].operation = "an_extremely_long_operation_name_".repeat(8);
    update(&mut m, Msg::AuditLoaded(entries), NOW);
    let mut sim = drawn(&m);
    let short = sim.find("operation_number_0").unwrap();
    let long = sim
        .find("an_extremely_long_operation_name_".repeat(8).as_str())
        .unwrap();
    let (a, b) = (short.visible_bounds().unwrap(), long.visible_bounds());
    let b = b.expect("the long operation is visible (clipped)");
    assert!(
        (a.height - b.height).abs() < 1.0,
        "short {} high, long {} high: it wrapped",
        a.height,
        b.height
    );
}

#[test]
fn scrolling_the_activity_list_moves_it() {
    let mut m = model();
    update(&mut m, Msg::Navigate(Screen::Activity), NOW);
    update(&mut m, Msg::AuditLoaded(long_log(200)), NOW);
    let dir = tempfile::TempDir::new().unwrap();
    let theme = style::theme_for(false);

    let mut sim = drawn(&m);
    let before = sim.snapshot(&theme).unwrap();
    assert!(before.matches_hash(dir.path().join("before")).unwrap()); // writes it

    sim.point_at(Point::new(600.0, 400.0));
    sim.simulate([iced::Event::Mouse(mouse::Event::WheelScrolled {
        delta: mouse::ScrollDelta::Lines { x: 0.0, y: -10.0 },
    })]);
    let after = sim.snapshot(&theme).unwrap();
    assert!(
        !after.matches_hash(dir.path().join("before")).unwrap(),
        "the list did not move"
    );
}

#[test]
fn the_access_token_is_masked_and_never_drawn_as_text() {
    let token = "feedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedfacefeedface";
    let mut m = model();
    update(&mut m, Msg::Navigate(Screen::Agents), NOW);
    update(
        &mut m,
        Msg::ServerLoaded(ServerStatus::Running {
            port: 20123,
            token: Hidden::new(token),
        }),
        NOW,
    );
    update(
        &mut m,
        Msg::AgentsLoaded(vec![DetectedAgent {
            id: AgentId::ClaudeCode,
            installed: true,
            found: "x".to_string(),
            connection: Connection::unknown(),
        }]),
        NOW,
    );
    update(&mut m, Msg::ShowConnect(Some(AgentId::ClaudeCode)), NOW);
    let mut sim = drawn(&m);
    assert!(sim.find("Access token").is_ok());
    assert!(
        sim.find(token).is_err(),
        "the token must not be text on screen"
    );
    sim.click("Copy").unwrap();
    assert!(matches!(messages(sim).as_slice(), [Msg::CopyToken]));
    let mut sim = drawn(&m);
    sim.click("Copy settings").unwrap();
    assert!(matches!(
        messages(sim).as_slice(),
        [Msg::CopySnippet(AgentId::ClaudeCode)]
    ));
}

#[test]
fn every_screen_draws_in_both_themes_without_panicking() {
    for screen in [
        Screen::FirstRun,
        Screen::Services,
        Screen::Activity,
        Screen::Agents,
        Screen::Settings,
    ] {
        let mut m = model();
        update(&mut m, Msg::Navigate(screen), NOW);
        let dir = tempfile::TempDir::new().unwrap();
        let mut hashes = Vec::new();
        for dark in [false, true] {
            let mut sim = drawn(&m);
            let snap = sim.snapshot(&style::theme_for(dark)).unwrap();
            let file = dir.path().join(format!("{dark}"));
            assert!(snap.matches_hash(&file).unwrap());
            hashes.push(
                std::fs::read_to_string(dir.path().join(format!("{dark}-tiny-skia.sha256")))
                    .unwrap(),
            );
        }
        assert_ne!(
            hashes[0], hashes[1],
            "{screen:?} looks the same in both themes"
        );
    }
}

#[test]
fn the_theme_buttons_pick_a_theme() {
    let mut m = model();
    update(&mut m, Msg::Navigate(Screen::Settings), NOW);
    for (label, theme) in [
        ("Light", crate::prefs::ThemePref::Light),
        ("Dark", crate::prefs::ThemePref::Dark),
        ("Match the system", crate::prefs::ThemePref::System),
    ] {
        let mut sim = drawn(&m);
        sim.click(label).unwrap();
        assert!(matches!(messages(sim).as_slice(), [Msg::SetTheme(t)] if *t == theme));
    }
    let mut sim = drawn(&m);
    sim.click("Copy path").unwrap();
    assert!(matches!(messages(sim).as_slice(), [Msg::CopyConfigPath]));
    let _ = Theme::Light;
}

fn running(m: &mut Model) {
    update(
        m,
        Msg::ServerLoaded(ServerStatus::Running {
            port: 20123,
            token: Hidden::new("ab".repeat(32)),
        }),
        NOW,
    );
}

fn with_agent(m: &mut Model, state: crate::agents::ConnState) {
    update(
        m,
        Msg::AgentsLoaded(vec![DetectedAgent {
            id: AgentId::ClaudeCode,
            installed: true,
            found: "`claude` is on your PATH".to_string(),
            connection: Connection {
                file: "/home/test/.claude.json".to_string(),
                state,
                project_entries: 0,
                project_folders: Vec::new(),
            },
        }]),
        NOW,
    );
}

#[test]
fn a_notice_does_not_move_the_page_under_it() {
    for (screen, anchor) in [(Screen::Agents, "Refresh"), (Screen::Settings, "Reset")] {
        let mut m = model();
        update(&mut m, Msg::Navigate(screen), NOW);
        let top = |m: &Model| {
            let mut sim = drawn(m);
            sim.find(anchor)
                .unwrap_or_else(|_| panic!("{anchor} is on {screen:?}"))
                .visible_bounds()
                .unwrap()
        };
        let before = top(&m);
        update(
            &mut m,
            Msg::LinkFailed("Could not open the browser.".to_string()),
            NOW,
        );
        assert!(m.notice.is_some());
        let mut sim = drawn(&m);
        assert!(
            sim.find("Could not open the browser.").is_ok(),
            "the notice is drawn"
        );
        assert_eq!(top(&m), before, "{screen:?} moved when a notice appeared");
    }
}

#[test]
fn the_agents_screen_offers_to_set_up_the_server_and_connect_without_a_terminal() {
    let mut m = model();
    update(&mut m, Msg::Navigate(Screen::Agents), NOW);
    update(&mut m, Msg::ServiceLoaded(ServiceState::NotRegistered), NOW);
    with_agent(&mut m, crate::agents::ConnState::NotConnected);
    let mut sim = drawn(&m);
    sim.click("Set up the Nexus server").unwrap();
    assert!(matches!(
        messages(sim).as_slice(),
        [Msg::ServiceDo(ServiceAction::SetUp)]
    ));

    running(&mut m);
    update(
        &mut m,
        Msg::ServiceLoaded(ServiceState::Registered {
            running: true,
            up_to_date: true,
        }),
        NOW,
    );
    let mut sim = drawn(&m);
    sim.click("Connect").unwrap();
    assert!(matches!(
        messages(sim).as_slice(),
        [Msg::ConnectAgent(AgentId::ClaudeCode)]
    ));
    let mut sim = drawn(&m);
    sim.click("Stop").unwrap();
    assert!(matches!(
        messages(sim).as_slice(),
        [Msg::ServiceDo(ServiceAction::Stop)]
    ));
}

#[test]
fn a_busy_service_button_says_so_and_does_nothing() {
    let mut m = model();
    update(&mut m, Msg::Navigate(Screen::Agents), NOW);
    update(&mut m, Msg::ServiceLoaded(ServiceState::NotRegistered), NOW);
    update(&mut m, Msg::ServiceDo(ServiceAction::SetUp), NOW);
    let mut sim = drawn(&m);
    assert!(sim.find("Working…").is_ok());
    let _ = sim.click("Working…");
    assert!(messages(sim).is_empty(), "a disabled button sends nothing");
}

#[test]
fn an_agent_with_another_nexus_entry_asks_before_replacing_it() {
    let mut m = model();
    update(&mut m, Msg::Navigate(Screen::Agents), NOW);
    running(&mut m);
    with_agent(
        &mut m,
        crate::agents::ConnState::Elsewhere {
            what: "http://127.0.0.1:3939/mcp".to_string(),
        },
    );
    let mut sim = drawn(&m);
    sim.click("Replace…").unwrap();
    let msgs = messages(sim);
    assert!(matches!(
        msgs.as_slice(),
        [Msg::ConnectAgent(AgentId::ClaudeCode)]
    ));
    for msg in msgs {
        update(&mut m, msg, NOW);
    }
    let mut sim = drawn(&m);
    assert!(sim.find("Replace the nexus server in Claude Code?").is_ok());
    sim.click("Replace it").unwrap();
    assert!(matches!(messages(sim).as_slice(), [Msg::ConfirmReplace]));
    let mut sim = drawn(&m);
    sim.click("Cancel").unwrap();
    assert!(matches!(messages(sim).as_slice(), [Msg::CloseDialog]));
}

#[test]
fn a_connected_agent_can_be_disconnected() {
    let mut m = model();
    update(&mut m, Msg::Navigate(Screen::Agents), NOW);
    running(&mut m);
    with_agent(&mut m, crate::agents::ConnState::Connected);
    let mut sim = drawn(&m);
    assert!(sim.find("Connected").is_ok());
    sim.click("Disconnect").unwrap();
    assert!(matches!(
        messages(sim).as_slice(),
        [Msg::DisconnectAgent(AgentId::ClaudeCode)]
    ));
}

#[test]
fn nothing_the_user_reads_tells_them_to_use_a_terminal() {
    // The panel does these things itself now. Scan the text the user can read, not the
    // comments around it.
    for (name, source) in [
        ("view.rs", include_str!("../ui/view.rs")),
        ("model.rs", include_str!("../model.rs")),
        ("backend.rs", include_str!("../backend.rs")),
        ("service.rs", include_str!("../service.rs")),
        ("connect.rs", include_str!("../connect.rs")),
        ("update.rs", include_str!("../update.rs")),
    ] {
        for (n, line) in source.lines().enumerate() {
            if line.trim_start().starts_with("//") {
                continue;
            }
            let lower = line.to_lowercase();
            if !lower.contains('"') {
                continue;
            }
            // "nexus server" is fine; the command `nexus serve` is not.
            let command = lower
                .match_indices("nexus serve")
                .any(|(at, found)| !lower[at + found.len()..].starts_with('r'));
            assert!(
                !lower.contains("terminal") && !command,
                "{name}:{} mentions a terminal in text the user reads: {line}",
                n + 1
            );
        }
    }
}

#[test]
fn a_check_line_is_marked_as_a_check_and_says_nothing_was_run() {
    let mut m = model();
    update(&mut m, Msg::Navigate(Screen::Activity), NOW);
    let mut log = long_log(2);
    log[1].check = true;
    log[1].operation = "request_access".to_string();
    update(&mut m, Msg::AuditLoaded(log), NOW);
    {
        let mut sim = drawn(&m);
        assert!(sim.find("Checked").is_ok(), "the row says it was a check");
    }
    update(&mut m, Msg::SelectAudit(Some(1)), NOW);
    let mut sim = drawn(&m);
    assert!(
        sim.find("claude-code asked whether it may run request_access on supabase (account Work). This was only a check: nothing was run.")
            .is_ok()
    );
}

#[test]
fn the_updates_card_checks_on_request_and_links_to_a_found_release() {
    use crate::update::{Release, UpdateCheck};
    let mut m = model();
    update(&mut m, Msg::Navigate(Screen::Settings), NOW);
    let mut sim = drawn(&m);
    sim.click("Check for updates").unwrap();
    assert!(matches!(messages(sim).as_slice(), [Msg::CheckUpdates]));

    update(&mut m, Msg::CheckUpdates, NOW);
    {
        let mut sim = drawn(&m);
        assert!(sim.find("Checking…").is_ok());
        let _ = sim.click("Checking…");
        assert!(messages(sim).is_empty(), "no second check while one runs");
    }

    for (result, expected) in [
        (
            Ok(UpdateCheck::NotConfigured),
            "Update checking is not switched on in this build yet: it has no release channel to ask.",
        ),
        (Ok(UpdateCheck::UpToDate), "You have the newest version."),
        (Err("It was ignored.".to_string()), "It was ignored."),
    ] {
        update(&mut m, Msg::UpdatesChecked(result), NOW);
        let mut sim = drawn(&m);
        assert!(sim.find(expected).is_ok(), "{expected}");
    }

    update(
        &mut m,
        Msg::UpdatesChecked(Ok(UpdateCheck::Available(Release {
            version: "9.9.9".to_string(),
            notes: "Faster.".to_string(),
            page: "https://example.test/9.9.9".to_string(),
        }))),
        NOW,
    );
    let mut sim = drawn(&m);
    assert!(sim.find("Nexus 9.9.9 is available.").is_ok());
    sim.click("Open the download page").unwrap();
    assert!(matches!(messages(sim).as_slice(), [Msg::OpenReleasePage]));
}

#[test]
fn the_notice_does_not_swallow_clicks_on_the_page_under_it() {
    let mut m = model();
    update(&mut m, Msg::Navigate(Screen::Agents), NOW);
    running(&mut m);
    with_agent(&mut m, crate::agents::ConnState::Connected);
    update(
        &mut m,
        Msg::LinkFailed("Could not open the browser.".to_string()),
        NOW,
    );
    for (label, expected) in [
        ("Refresh", Msg::Refresh),
        ("Disconnect", Msg::DisconnectAgent(AgentId::ClaudeCode)),
    ] {
        let mut sim = drawn(&m);
        sim.click(label).unwrap();
        let msgs = messages(sim);
        assert!(
            matches!(msgs.as_slice(), [first] if format!("{first:?}") == format!("{expected:?}")),
            "{label} with a notice showing: {msgs:?}"
        );
    }
    let mut sim = drawn(&m);
    sim.click("Dismiss").unwrap();
    assert!(matches!(messages(sim).as_slice(), [Msg::DismissNotice]));
}

#[test]
fn the_agent_card_names_a_project_folder_that_overrides_nexus() {
    let mut m = model();
    update(&mut m, Msg::Navigate(Screen::Agents), NOW);
    running(&mut m);
    update(
        &mut m,
        Msg::AgentsLoaded(vec![DetectedAgent {
            id: AgentId::ClaudeCode,
            installed: true,
            found: "x".to_string(),
            connection: Connection {
                file: "/home/test/.claude.json".to_string(),
                state: crate::agents::ConnState::Connected,
                project_entries: 1,
                project_folders: vec!["/home/test/repo-old".to_string()],
            },
        }]),
        NOW,
    );
    // The card shows one warning chip, not the paragraph.
    let expected = "1 project has its own nexus entry, and inside that project it takes priority over this one. Nexus never edits project files, so change or remove it yourself. In: /home/test/repo-old.";
    let chip = "1 project uses its own nexus entry";
    let mut sim = drawn(&m);
    assert!(sim.find(chip).is_ok(), "the chip is on the card");
    assert!(sim.find(expected).is_err(), "the explanation starts closed");
    drop(sim);

    // Pressing it asks to open the list; open, the explanation and the folder are there.
    let mut sim = drawn(&m);
    sim.click(chip).unwrap();
    assert!(matches!(
        messages(sim).as_slice(),
        [Msg::ToggleOverrides(AgentId::ClaudeCode)]
    ));
    update(&mut m, Msg::ToggleOverrides(AgentId::ClaudeCode), NOW);
    let mut sim = drawn(&m);
    assert!(sim.find(expected).is_ok(), "the open list has the folder");
    drop(sim);
    // Pressing it again closes it.
    update(&mut m, Msg::ToggleOverrides(AgentId::ClaudeCode), NOW);
    let mut sim = drawn(&m);
    assert!(sim.find(expected).is_err());
}

#[test]
fn the_override_chip_counts_and_never_shows_an_address() {
    let mut m = model();
    update(&mut m, Msg::Navigate(Screen::Agents), NOW);
    running(&mut m);
    update(
        &mut m,
        Msg::AgentsLoaded(vec![DetectedAgent {
            id: AgentId::ClaudeCode,
            installed: true,
            found: "x".to_string(),
            connection: Connection {
                file: "/home/test/.claude.json".to_string(),
                state: crate::agents::ConnState::Connected,
                project_entries: 3,
                project_folders: vec![
                    "/home/test/a".to_string(),
                    "/home/test/b".to_string(),
                    "/home/test/c".to_string(),
                ],
            },
        }]),
        NOW,
    );
    update(&mut m, Msg::ToggleOverrides(AgentId::ClaudeCode), NOW);
    let mut sim = drawn(&m);
    assert!(sim.find("3 projects use their own nexus entry").is_ok());
    // Open: the explanation names the folders, and nothing in the card is a server address
    // or the token.
    let shown = crate::agents::overrides_text(3, &m.agents[0].connection.project_folders);
    assert!(sim.find(shown.as_str()).is_ok());
    assert!(
        !shown.contains("127.0.0.1") && !shown.contains("http"),
        "{shown}"
    );
}

#[test]
fn leaving_the_screen_closes_the_override_list() {
    let mut m = model();
    update(&mut m, Msg::ToggleOverrides(AgentId::ClaudeCode), NOW);
    assert!(m.overrides_open.contains(&AgentId::ClaudeCode));
    update(&mut m, Msg::Navigate(Screen::Agents), NOW);
    assert!(m.overrides_open.is_empty());
}

fn account(label: &str, mode: Mode) -> Account {
    Account {
        id: format!("acc_{label}"),
        service: "supabase".to_string(),
        label: label.to_string(),
        mode,
    }
}

#[test]
fn only_an_account_on_safe_writes_has_the_writes_on_chip() {
    let mut m = model();
    update(
        &mut m,
        Msg::AccountsLoaded(Ok(vec![
            account("Work", Mode::ReadOnly),
            account("Staging", Mode::SafeWrites),
        ])),
        NOW,
    );
    let mut sim = drawn(&m);
    assert!(sim.find("Writes on").is_ok(), "Staging is on safe-writes");
    drop(sim);
    update(
        &mut m,
        Msg::AccountsLoaded(Ok(vec![account("Work", Mode::ReadOnly)])),
        NOW,
    );
    let mut sim = drawn(&m);
    assert!(sim.find("Writes on").is_err());
}

fn line(op: &str, decision: Verdict, reason: &str, check: bool) -> AuditEntry {
    AuditEntry {
        ts: "2026-12-18T10:00:00.000Z".to_string(),
        agent: "claude-code".to_string(),
        service: "supabase".to_string(),
        account: Some("Staging".to_string()),
        operation: op.to_string(),
        decision,
        reason: reason.to_string(),
        check,
    }
}

#[test]
fn an_activity_row_is_the_operation_with_one_muted_line_under_it() {
    let mut m = model();
    update(&mut m, Msg::Navigate(Screen::Activity), NOW);
    let reason = "write allowed: account 'Staging' is set to safe-writes";
    update(
        &mut m,
        Msg::AuditLoaded(vec![
            line("apply_migration", Verdict::Allow, reason, false),
            line("execute_sql", Verdict::Block, "read-only account", false),
            line("apply_migration", Verdict::Allow, reason, true),
        ]),
        NOW,
    );
    let mut sim = drawn(&m);
    assert!(sim.find("apply_migration").is_ok(), "the operation");
    let subline = format!("claude-code · supabase / Staging · {reason}");
    assert!(sim.find(subline.as_str()).is_ok(), "the muted line");
    assert!(sim.find("Allowed").is_ok() && sim.find("Blocked").is_ok());
    assert!(
        sim.find("Writes on").is_ok(),
        "a write that safe-writes let through"
    );
    drop(sim);

    // Not the blocked line, and not the check (nothing ran): no chip on these.
    for only in [
        line("execute_sql", Verdict::Block, "read-only account", false),
        line("apply_migration", Verdict::Allow, reason, true),
        line("list_tables", Verdict::Allow, "read-only tool", false),
    ] {
        update(&mut m, Msg::AuditLoaded(vec![only]), NOW);
        let mut sim = drawn(&m);
        assert!(sim.find("Writes on").is_err());
    }
}

#[test]
fn a_selected_activity_line_still_shows_the_whole_reason_under_the_clipped_one() {
    let mut m = model();
    update(&mut m, Msg::Navigate(Screen::Activity), NOW);
    let long = "Nexus only runs the read tools it has reviewed for Supabase, and this is a very long explanation that is far wider than the row will ever be";
    update(
        &mut m,
        Msg::AuditLoaded(vec![line("run_thing", Verdict::Block, long, false)]),
        NOW,
    );
    // Before selection the reason is only inside the joined (clipped) line.
    let mut sim = drawn(&m);
    assert!(sim.find(long).is_err());
    drop(sim);
    update(&mut m, Msg::SelectAudit(Some(0)), NOW);
    let mut sim = drawn(&m);
    assert!(sim.find(long).is_ok(), "the detail has it whole");
}
