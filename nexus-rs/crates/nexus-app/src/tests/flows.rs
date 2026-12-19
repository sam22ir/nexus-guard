//! The model and the real backend together, over a temporary folder.

use std::sync::Arc;
use std::time::Duration;

use nexus_auth::AuthError;
use nexus_core::accounts::AccountStore;
use nexus_core::audit::{AuditLog, AuditRecord, DEFAULT_MAX_BYTES};
use nexus_core::policy::{Mode, Verdict};
use nexus_core::secrets::{MemorySecretStore, Secret, SecretError, SecretStore, secret_key};

use crate::agents::{AgentEnv, AgentId, call_summary, detect};
use crate::backend::{Backend, LinkOpener, SystemOpener};
use crate::fake::Outcome;
use crate::hidden::Hidden;
use crate::model::*;
use crate::prefs::{self, Prefs, ThemePref};
use crate::server::{self, ServerStatus};
use crate::service::ServiceState;
use crate::tests::harness::Harness;
use crate::viewmodel::visible_activity;

fn flush(h: &Harness, service: &str, label: &str) -> Option<nexus_core::accounts::Account> {
    h.store()
        .accounts()
        .iter()
        .find(|a| a.service == service && a.label == label)
        .cloned()
}

fn phase(h: &Harness) -> AddPhase {
    h.model.add_dialog().expect("dialog").phase.clone()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn adding_an_account_saves_it_and_its_token() {
    let mut h = Harness::new();
    h.start_add("supabase", "Work");
    h.until("the sign-in to be waiting", |m| m.is_waiting())
        .await;
    assert_eq!(
        h.opened(1).await,
        ["https://sign-in.example.invalid/supabase/authorize?demo=1"],
        "the app opened the link itself"
    );
    h.until("the dialog to close", |m| m.dialog.is_none()).await;
    h.settle().await;

    let account = flush(&h, "supabase", "Work").expect("saved to accounts.json");
    assert_eq!(account.mode, Mode::ReadOnly, "new accounts are read-only");
    assert!(
        h.secrets
            .get(&secret_key("supabase", &account.id))
            .unwrap()
            .is_some(),
        "the token is in the keychain under account:<service>:<id>"
    );
    assert_eq!(h.model.accounts.len(), 1, "the list on screen was reloaded");
    assert_eq!(h.model.selected_service.as_deref(), Some("supabase"));
    let on_disk = std::fs::read_to_string(h.paths.accounts()).unwrap();
    assert!(
        !on_disk.contains("fake-access-token"),
        "no token in a Nexus file"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn github_shows_a_code_and_opens_the_verification_page() {
    let mut h = Harness::new();
    h.start_add("github", "Alex");
    h.until("the code", |m| m.is_waiting()).await;
    assert!(matches!(
        phase(&h),
        AddPhase::Waiting { flow: Flow::Device { ref user_code, .. }, .. }
            if user_code.expose() == "WDJB-MJHT"
    ));
    assert_eq!(h.opened(1).await, ["https://github.com/login/device"]);
    h.until("done", |m| m.dialog.is_none()).await;
    h.settle().await;
    assert!(flush(&h, "github", "Alex").is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancelling_a_waiting_sign_in_saves_nothing_and_frees_the_name() {
    let mut h = Harness::new();
    h.signin.set_outcome(Outcome::Hang);
    h.start_add("supabase", "Work");
    h.until("waiting", |m| m.is_waiting()).await;
    h.send(Msg::CancelSignIn);
    h.settle().await;
    assert!(h.model.dialog.is_none());
    assert!(h.store().accounts().is_empty(), "nothing saved");
    assert!(
        h.secrets
            .get(&secret_key("supabase", "anything"))
            .unwrap()
            .is_none()
    );
    assert!(h.model.notice.as_ref().unwrap().text.contains("cancelled"));

    // The name was never taken: signing in with it works.
    h.add_account("supabase", "Work").await;
    assert!(flush(&h, "supabase", "Work").is_some());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_taken_name_is_found_before_the_provider_is_contacted() {
    let mut h = Harness::new();
    h.add_account("supabase", "Work").await;
    let contacted = h.signin.begun().len();
    // The model's own list is stale on purpose, so the backend's check is what answers.
    h.model.accounts.clear();
    h.start_add("supabase", "work");
    h.until("the form to come back", |m| {
        matches!(m.add_dialog().map(|a| &a.phase), Some(AddPhase::Form))
            && m.add_dialog().is_some_and(|a| a.error.is_some())
    })
    .await;
    let error = h.model.add_dialog().unwrap().error.clone().unwrap();
    assert!(error.to_lowercase().contains("work"), "{error}");
    assert_eq!(
        h.signin.begun().len(),
        contacted,
        "the provider was not contacted"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sign_in_failures_reach_the_form_with_their_text() {
    let mut h = Harness::new();
    h.signin.fail_next_begin(AuthError::Refused(
        "Linear's sign-in is on another host.".to_string(),
    ));
    h.start_add("linear_missing", "x"); // unknown id: nothing opens
    assert!(h.model.dialog.is_none());

    h.start_add("vercel", "Work");
    h.until("the form", |m| {
        m.add_dialog().is_some_and(|a| a.error.is_some())
    })
    .await;
    assert_eq!(
        h.model.add_dialog().unwrap().error.as_deref(),
        Some("Linear's sign-in is on another host.")
    );

    h.signin.set_outcome(Outcome::Fail {
        after: Duration::from_millis(10),
        error: AuthError::Declined,
    });
    h.send(Msg::AddSubmit);
    h.until("declined", |m| {
        matches!(m.add_dialog().map(|a| &a.phase), Some(AddPhase::Form))
            && m.add_dialog()
                .is_some_and(|a| a.error == Some(AuthError::Declined.to_string()))
    })
    .await;
    assert!(h.store().accounts().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_backend_gives_up_at_its_deadline() {
    let h = Harness::new();
    h.signin.set_outcome(Outcome::Hang);
    let backend = h.backend.clone();
    backend
        .clone()
        .begin_sign_in(7, "vercel".to_string(), "Work".to_string(), false)
        .await
        .unwrap();
    let failure = backend
        .wait_sign_in(7, "Work".to_string(), false, Duration::from_millis(120))
        .await
        .unwrap_err();
    assert_eq!(failure.kind, FailureKind::TimedOut);
    assert_eq!(failure.message, AuthError::TimedOut.to_string());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn github_cannot_be_added_in_a_build_without_a_client_id() {
    let mut h = Harness::without_github();
    let github = h.model.service("github").unwrap();
    assert!(github.unavailable.as_deref().unwrap().contains("GitHub"));
    h.send(Msg::OpenAdd {
        service_id: "github".to_string(),
        existing: None,
    });
    assert!(h.model.dialog.is_none());
    assert_eq!(h.model.notice.as_ref().unwrap().kind, NoticeKind::Error);
    assert!(h.signin.begun().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_an_account_deletes_the_account_and_its_keychain_entry() {
    let mut h = Harness::new();
    h.add_account("supabase", "Work").await;
    h.add_account("supabase", "Personal").await;
    let work = flush(&h, "supabase", "Work").unwrap();
    let key = secret_key("supabase", &work.id);
    assert!(h.secrets.get(&key).unwrap().is_some());

    h.send(Msg::AskRemove {
        service: "supabase".to_string(),
        label: "Work".to_string(),
    });
    assert!(
        flush(&h, "supabase", "Work").is_some(),
        "asking removes nothing"
    );
    h.send(Msg::ConfirmRemove);
    h.until("removed", |m| m.accounts.len() == 1).await;
    h.settle().await;

    assert!(flush(&h, "supabase", "Work").is_none());
    assert!(flush(&h, "supabase", "Personal").is_some());
    assert!(
        h.secrets.get(&key).unwrap().is_none(),
        "the keychain entry is gone"
    );
}

/// A keychain that refuses to delete.
struct StuckKeychain(MemorySecretStore);

impl SecretStore for StuckKeychain {
    fn get(&self, key: &str) -> Result<Option<Secret>, SecretError> {
        self.0.get(key)
    }
    fn set(&self, key: &str, value: &Secret) -> Result<(), SecretError> {
        self.0.set(key, value)
    }
    fn delete(&self, _key: &str) -> Result<(), SecretError> {
        Err(SecretError::new("The system keychain is unavailable."))
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn if_the_keychain_refuses_the_account_stays_and_the_user_is_told() {
    let inner = MemorySecretStore::new();
    let mut h = Harness::with_secrets(Arc::new(StuckKeychain(inner)));
    h.add_account("vercel", "Work").await;
    h.send(Msg::AskRemove {
        service: "vercel".to_string(),
        label: "Work".to_string(),
    });
    h.send(Msg::ConfirmRemove);
    h.until("an error notice", |m| {
        m.notice
            .as_ref()
            .is_some_and(|n| n.kind == NoticeKind::Error)
    })
    .await;
    h.settle().await;
    assert!(
        flush(&h, "vercel", "Work").is_some(),
        "the account is still listed"
    );
    assert_eq!(h.model.accounts.len(), 1);
    assert!(
        h.model
            .notice
            .as_ref()
            .unwrap()
            .text
            .contains("keychain is unavailable")
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_mode_toggle_is_saved_where_the_server_reads_it() {
    let mut h = Harness::new();
    h.add_account("vercel", "Work").await;
    let toggle = || Msg::ToggleMode {
        service: "vercel".to_string(),
        label: "Work".to_string(),
    };
    h.send(toggle());
    h.until("safe writes", |m| m.accounts[0].mode == Mode::SafeWrites)
        .await;

    // What `nexus serve` sees: it re-opens the store on every call.
    let account = flush(&h, "vercel", "Work").unwrap();
    assert_eq!(account.mode, Mode::SafeWrites);
    let modes = std::fs::read_to_string(h.paths.modes()).unwrap();
    assert!(modes.contains(&account.id) && modes.contains("safe-writes"));

    h.send(toggle());
    h.until("read-only", |m| m.accounts[0].mode == Mode::ReadOnly)
        .await;
    assert_eq!(flush(&h, "vercel", "Work").unwrap().mode, Mode::ReadOnly);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn activity_reads_the_real_audit_file() {
    let mut h = Harness::new();
    let log = AuditLog::new(h.paths.audit(), DEFAULT_MAX_BYTES);
    for (agent, op, decision, reason) in [
        ("claude-code", "list_projects", Verdict::Allow, "a read"),
        (
            "codex",
            "create_issue",
            Verdict::Block,
            "not on the read list",
        ),
        (
            "claude-code",
            "delete_project",
            Verdict::Block,
            "destructive",
        ),
    ] {
        log.append(&AuditRecord {
            agent: agent.to_string(),
            service: "supabase".to_string(),
            account: Some("Work".to_string()),
            operation: op.to_string(),
            decision,
            reason: reason.to_string(),
            check: false,
        })
        .unwrap();
    }
    h.send(Msg::Navigate(Screen::Activity));
    h.until("the log", |m| m.audit.len() == 3).await;
    h.send(Msg::SetAuditFilter(AuditFilter::Blocked));
    assert_eq!(visible_activity(&h.model).len(), 2);
    h.send(Msg::AuditSearch("codex".to_string()));
    let rows = visible_activity(&h.model);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].entry.reason, "not on the read list");
    // Agents: the same lines say which agents have called.
    assert_eq!(call_summary(&h.model.audit, AgentId::ClaudeCode).calls, 2);
    assert_eq!(call_summary(&h.model.audit, AgentId::Codex).calls, 1);
    assert_eq!(call_summary(&h.model.audit, AgentId::Cursor).calls, 0);
    assert!(
        call_summary(&h.model.audit, AgentId::ClaudeCode)
            .last_ts
            .is_some()
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reset_removes_what_it_says_and_keeps_the_server_settings() {
    let mut h = Harness::new();
    h.add_account("supabase", "Work").await;
    h.add_account("vercel", "Side").await;
    h.send(Msg::SetTheme(ThemePref::Dark));
    h.settle().await;
    AuditLog::new(h.paths.audit(), 64)
        .append(&AuditRecord {
            agent: "a".to_string(),
            service: "s".to_string(),
            account: None,
            operation: "o".to_string(),
            decision: Verdict::Allow,
            reason: "r".to_string(),
            check: false,
        })
        .unwrap();
    std::fs::write(h.paths.custom_services(), "{}").unwrap();
    let server_file = nexus_mcp::local::LocalAccess::load_or_create(&h.paths).unwrap();
    let work_id = flush(&h, "supabase", "Work").unwrap().id;

    h.send(Msg::AskReset);
    h.send(Msg::ConfirmReset);
    h.until("reset", |m| {
        m.accounts.is_empty() && m.screen == Screen::FirstRun
    })
    .await;
    h.settle().await;

    for file in [
        h.paths.accounts(),
        h.paths.modes(),
        h.paths.audit(),
        h.paths.custom_services(),
        prefs::prefs_path(&h.paths),
    ] {
        assert!(!file.exists(), "{} should be gone", file.display());
    }
    assert!(
        h.secrets
            .get(&secret_key("supabase", &work_id))
            .unwrap()
            .is_none(),
        "keychain entries are deleted"
    );
    let after = nexus_mcp::local::LocalAccess::load(&h.paths)
        .unwrap()
        .unwrap();
    assert_eq!(
        after.port(),
        server_file.port(),
        "agents keep their address"
    );
    assert_eq!(after.token().expose(), server_file.token().expose());
    assert!(
        h.model
            .notice
            .as_ref()
            .unwrap()
            .text
            .contains("2 accounts removed")
    );
    assert_eq!(h.backend.load_prefs(), Prefs::default());
}

/// The old Node/Tauri app keeps `custom-services.json`, `write-grants.json` and
/// `binding-scopes.json` in `nexus-guard`. Reset must leave them alone, both when they
/// sit next to this program's folder (the default layout) and when `NEXUS_CONFIG_DIR`
/// makes them share one.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reset_never_touches_the_old_apps_files() {
    let mut h = Harness::new();
    h.add_account("vercel", "Work").await;
    let parent = h.paths.dir().parent().unwrap().to_path_buf();
    let mut old = Vec::new();
    for dir in [parent, h.paths.dir()] {
        for name in nexus_core::config_dir::OLD_APP_FILES {
            let file = dir.join(name);
            std::fs::write(&file, "{\"old\":true}").unwrap();
            old.push(file);
        }
    }
    h.send(Msg::AskReset);
    h.send(Msg::ConfirmReset);
    h.until("reset", |m| {
        m.accounts.is_empty() && m.screen == Screen::FirstRun
    })
    .await;
    h.settle().await;
    for file in old {
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            "{\"old\":true}",
            "{} must be untouched",
            file.display()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reset_stops_before_deleting_files_if_the_keychain_refuses() {
    let mut h = Harness::with_secrets(Arc::new(StuckKeychain(MemorySecretStore::new())));
    h.add_account("vercel", "Work").await;
    h.send(Msg::AskReset);
    h.send(Msg::ConfirmReset);
    h.until("an error", |m| {
        m.notice
            .as_ref()
            .is_some_and(|n| n.kind == NoticeKind::Error)
    })
    .await;
    h.settle().await;
    assert!(h.paths.accounts().exists(), "nothing was deleted");
    assert_eq!(h.model.accounts.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_theme_is_saved_and_a_damaged_settings_file_means_defaults() {
    // The save runs on a blocking thread and sends nothing back, so wait for the file
    // itself (a fixed pause failed on a busy machine).
    async fn saved(h: &Harness, theme: ThemePref) {
        for _ in 0..250 {
            if h.backend.load_prefs().theme == theme {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }
    let mut h = Harness::new();
    h.send(Msg::SetTheme(ThemePref::Light));
    saved(&h, ThemePref::Light).await;
    assert_eq!(h.backend.load_prefs().theme, ThemePref::Light);
    h.send(Msg::SetTheme(ThemePref::Dark));
    saved(&h, ThemePref::Dark).await;
    assert_eq!(h.backend.load_prefs().theme, ThemePref::Dark);

    std::fs::write(prefs::prefs_path(&h.paths), "{ not json").unwrap();
    assert_eq!(h.backend.load_prefs(), Prefs::default());
    std::fs::write(prefs::prefs_path(&h.paths), r#"{"theme":"purple"}"#).unwrap();
    assert_eq!(h.backend.load_prefs(), Prefs::default());
    std::fs::write(prefs::prefs_path(&h.paths), r#"{"theme":"dark"}"#).unwrap();
    assert_eq!(
        h.backend.load_prefs().theme,
        ThemePref::Dark,
        "unknown keys use defaults"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_server_status_follows_local_server_json_and_healthz() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let h = Harness::new();
    let timeout = Duration::from_millis(500);
    assert_eq!(server::probe(&h.paths, timeout), ServerStatus::NotSetUp);
    assert!(
        !h.paths.dir().join("local-server.json").exists(),
        "probing never creates it"
    );

    std::fs::create_dir_all(h.paths.dir()).unwrap();
    std::fs::write(h.paths.dir().join("local-server.json"), "garbage").unwrap();
    assert!(matches!(
        server::probe(&h.paths, timeout),
        ServerStatus::Unreadable(_)
    ));
    std::fs::remove_file(h.paths.dir().join("local-server.json")).unwrap();

    // A port nothing listens on: stopped.
    let free = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let write_file = |port: u16| {
        std::fs::write(
            h.paths.dir().join("local-server.json"),
            format!(
                r#"{{"version":1,"port":{port},"token":"{}"}}"#,
                "ab".repeat(32)
            ),
        )
        .unwrap();
    };
    write_file(free);
    let status = server::probe(&h.paths, timeout);
    assert!(matches!(status, ServerStatus::Stopped { port, .. } if port == free));
    assert!(!status.is_running());

    // A listener that answers like the Nexus server: running.
    let serve = |body: &'static str| {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                let mut buf = [0u8; 512];
                let n = stream.read(&mut buf).unwrap_or(0);
                let request = String::from_utf8_lossy(&buf[..n]).to_string();
                assert!(request.starts_with("GET /healthz HTTP/1.1"), "{request}");
                assert!(request.contains("Host: 127.0.0.1:"));
                assert!(
                    !request.to_lowercase().contains("authorization"),
                    "no token is sent"
                );
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        port
    };
    let port = serve(r#"{"ok":true,"service":"nexus-http","transport":"streamable-http"}"#);
    write_file(port);
    let status = server::probe(&h.paths, timeout);
    assert!(status.is_running(), "{status:?}");
    assert_eq!(
        status.url().unwrap(),
        format!("http://127.0.0.1:{port}/mcp")
    );
    assert_eq!(status.token().unwrap().expose().len(), 64);

    // Something else on the port is not Nexus.
    let port = serve(r#"{"ok":true,"service":"something-else"}"#);
    write_file(port);
    assert!(!server::probe(&h.paths, timeout).is_running());
}

#[test]
fn agents_are_found_by_program_or_by_their_folder() {
    let dir = tempfile::TempDir::new().unwrap();
    let home = dir.path().join("home");
    let bin = dir.path().join("bin");
    std::fs::create_dir_all(home.join(".codex")).unwrap();
    std::fs::create_dir_all(home.join(".config/opencode")).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("claude"), "").unwrap();
    let apps = dir.path().join("apps");
    std::fs::create_dir_all(apps.join("Cursor.app")).unwrap();

    let found = detect(&AgentEnv {
        home: Some(home.clone()),
        path_dirs: vec![bin],
        app_dirs: vec![apps],
        ..AgentEnv::default()
    });
    let get = |id| found.iter().find(|a| a.id == id).unwrap();
    assert!(get(AgentId::ClaudeCode).installed);
    assert!(get(AgentId::ClaudeCode).found.contains("PATH"));
    assert!(get(AgentId::Codex).installed);
    assert!(get(AgentId::Codex).found.contains(".codex"));
    assert!(get(AgentId::OpenCode).installed);
    assert!(get(AgentId::Cursor).installed);
    assert!(!get(AgentId::GeminiCli).installed);
    assert_eq!(get(AgentId::GeminiCli).found, "not found on this computer");

    let nothing = detect(&AgentEnv::default());
    assert!(nothing.iter().all(|a| !a.installed));
}

#[test]
fn audit_names_are_matched_loosely_to_agents() {
    assert!(AgentId::ClaudeCode.matches_audit_name("claude-code"));
    assert!(AgentId::Codex.matches_audit_name("Codex-MCP-Client"));
    assert!(AgentId::GeminiCli.matches_audit_name("gemini-cli-mcp-client"));
    assert!(!AgentId::Cursor.matches_audit_name("claude-code"));
    assert!(!AgentId::OpenCode.matches_audit_name("unknown agent"));
}

#[test]
fn only_https_links_are_ever_opened() {
    let opener = SystemOpener;
    for bad in [
        "http://example.com",
        "file:///etc/passwd",
        "javascript:alert(1)",
        "ftp://x",
        "https://exa mple.com",
        "https://example.com/\nsecond",
        "",
    ] {
        assert!(opener.open(bad).is_err(), "{bad:?} must be refused");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_services_come_from_the_real_catalog() {
    let h = Harness::new();
    let services = h.backend.services();
    assert_eq!(
        services.len(),
        26,
        "24 remote services plus Supabase and GitHub"
    );
    let github = services.iter().find(|s| s.id == "github").unwrap();
    assert_eq!(github.how, SignInHow::DeviceCode);
    assert_eq!(github.host.as_deref(), Some("api.githubcopilot.com"));
    assert!(github.unavailable.is_none());
    let supabase = services.iter().find(|s| s.id == "supabase").unwrap();
    assert_eq!(supabase.how, SignInHow::Browser);
    assert!(services.iter().all(|s| s.how != SignInHow::None));
    // Accounts the server would also see:
    let _ = AccountStore::open(&h.paths).unwrap();
}

/// A pretend running server: the address and token the real one would have written.
fn pretend_server(h: &mut Harness) -> String {
    let token = "ab".repeat(32);
    std::fs::create_dir_all(h.paths.dir()).unwrap();
    std::fs::write(
        h.paths.dir().join("local-server.json"),
        format!(r#"{{"version":1,"port":23456,"token":"{token}"}}"#),
    )
    .unwrap();
    h.send(Msg::ServerLoaded(ServerStatus::Running {
        port: 23456,
        token: Hidden::new(token.clone()),
    }));
    token
}

fn claude_file(h: &Harness) -> std::path::PathBuf {
    crate::connect::config_file(AgentId::ClaudeCode, &h.backend_env()).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connecting_an_agent_replaces_the_old_entry_after_asking_and_keeps_a_backup() {
    let mut h = Harness::new();
    let token = pretend_server(&mut h);
    let file = claude_file(&h);
    std::fs::write(
        &file,
        r#"{
  "theme": "dark",
  "mcpServers": {
    "nexus": { "type": "http", "url": "http://127.0.0.1:3939/mcp" },
    "other": { "command": "other-server" }
  }
}
"#,
    )
    .unwrap();
    h.send(Msg::Navigate(Screen::Agents));
    h.until("the agents to load", |m| {
        m.agents
            .iter()
            .any(|a| a.id == AgentId::ClaudeCode && a.connection.file.ends_with(".claude.json"))
    })
    .await;
    let seen = h
        .model
        .agents
        .iter()
        .find(|a| a.id == AgentId::ClaudeCode)
        .unwrap();
    assert!(
        matches!(&seen.connection.state, crate::agents::ConnState::Elsewhere { what } if what.contains("3939")),
        "{:?}",
        seen.connection.state
    );

    // Connect asks first; nothing is written yet.
    let before = std::fs::read_to_string(&file).unwrap();
    h.send(Msg::ConnectAgent(AgentId::ClaudeCode));
    assert!(matches!(
        h.model.dialog,
        Some(Dialog::ConfirmReplace { .. })
    ));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), before);

    h.send(Msg::ConfirmReplace);
    h.until("the notice", |m| m.notice.is_some()).await;
    h.settle().await;
    let notice = h.model.notice.clone().unwrap();
    assert_eq!(notice.kind, NoticeKind::Info, "{}", notice.text);
    assert!(
        !notice.text.contains(&token),
        "the notice never has the token"
    );

    let after: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(after["theme"], "dark");
    assert_eq!(after["mcpServers"]["other"]["command"], "other-server");
    assert_eq!(
        after["mcpServers"]["nexus"]["url"],
        "http://127.0.0.1:23456/mcp"
    );
    assert_eq!(
        after["mcpServers"]["nexus"]["headers"]["Authorization"],
        format!("Bearer {token}")
    );
    let backups: Vec<_> = std::fs::read_dir(file.parent().unwrap())
        .unwrap()
        .filter_map(Result::ok)
        .filter(|e| e.file_name().to_string_lossy().contains("nexus-backup"))
        .collect();
    assert_eq!(backups.len(), 1);
    assert_eq!(std::fs::read_to_string(backups[0].path()).unwrap(), before);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &std::path::Path| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&file), 0o600, "a file holding the token is private");
        assert_eq!(mode(&backups[0].path()), 0o600);
    }
    assert!(h.model.agents.iter().any(|a| a.id == AgentId::ClaudeCode
        && a.connection.state == crate::agents::ConnState::Connected));

    // Disconnecting removes only the nexus entry.
    h.send(Msg::DisconnectAgent(AgentId::ClaudeCode));
    h.until("the notice to say disconnected", |m| {
        m.notice
            .as_ref()
            .is_some_and(|n| n.text.contains("Disconnected"))
    })
    .await;
    let gone: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert!(gone["mcpServers"].get("nexus").is_none());
    assert_eq!(gone["mcpServers"]["other"]["command"], "other-server");
    assert_eq!(gone["theme"], "dark");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connecting_with_no_server_writes_nothing_and_says_why() {
    let mut h = Harness::new();
    let file = claude_file(&h);
    h.send(Msg::ConnectAgent(AgentId::ClaudeCode));
    let notice = h.model.notice.clone().unwrap();
    assert_eq!(notice.kind, NoticeKind::Error);
    assert!(!notice.text.to_lowercase().contains("terminal"));
    assert!(!file.exists());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn first_run_connects_the_ticked_agents_and_leaves_the_rest() {
    let mut h = Harness::new();
    pretend_server(&mut h);
    h.send(Msg::FirstRunToggleAgent(AgentId::Codex));
    h.send(Msg::FirstRunFinish);
    h.until("the notice", |m| m.notice.is_some()).await;
    let codex = crate::connect::config_file(AgentId::Codex, &h.backend_env()).unwrap();
    let text = std::fs::read_to_string(&codex).unwrap();
    assert!(text.contains("[mcp_servers.nexus]"), "{text}");
    assert!(
        !claude_file(&h).exists(),
        "an agent that was not ticked is left alone"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_login_service_buttons_go_through_the_fake_service() {
    let mut h = Harness::new();
    h.send(Msg::Navigate(Screen::Agents));
    h.until("the service state", |m| m.service.is_some()).await;
    assert_eq!(h.model.service, Some(ServiceState::NotRegistered));

    h.send(Msg::ServiceDo(ServiceAction::SetUp));
    assert_eq!(h.model.service_busy, Some(ServiceAction::SetUp));
    // A second click while one is running does nothing.
    h.send(Msg::ServiceDo(ServiceAction::Stop));
    h.until("the service to finish", |m| m.service_busy.is_none())
        .await;
    assert_eq!(h.service.calls(), vec!["register(true)".to_string()]);
    assert!(matches!(
        h.model.service,
        Some(ServiceState::Registered { running: true, .. })
    ));

    h.send(Msg::ServiceDo(ServiceAction::Stop));
    h.until("stopped", |m| {
        matches!(
            m.service,
            Some(ServiceState::Registered { running: false, .. })
        )
    })
    .await;
    h.send(Msg::ServiceDo(ServiceAction::Remove));
    h.until("removed", |m| {
        m.service == Some(ServiceState::NotRegistered)
    })
    .await;
    assert_eq!(
        h.service.calls(),
        vec!["register(true)", "stop", "unregister"]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_service_action_shows_the_reason_and_frees_the_button() {
    let mut h = Harness::new();
    h.service.fail_next("systemd said no");
    h.send(Msg::ServiceDo(ServiceAction::SetUp));
    h.until("the failure", |m| m.service_busy.is_none()).await;
    let notice = h.model.notice.clone().unwrap();
    assert_eq!(notice.kind, NoticeKind::Error);
    assert!(notice.text.contains("systemd said no"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn checking_for_updates_with_no_channel_makes_no_request_and_says_so() {
    let fetcher = Arc::new(crate::fake::FakeFetcher::new());
    let mut h = Harness::with_updates(
        crate::update::UpdateConfig {
            public_key_b64: String::new(),
            manifest_url: String::new(),
        },
        fetcher.clone(),
    );
    assert_eq!(
        h.model.updates,
        UpdateState::Idle,
        "nothing is asked at start"
    );
    h.send(Msg::CheckUpdates);
    assert_eq!(h.model.updates, UpdateState::Checking);
    h.until("the answer", |m| m.updates != UpdateState::Checking)
        .await;
    assert_eq!(
        h.model.updates,
        UpdateState::Done(crate::update::UpdateCheck::NotConfigured)
    );
    assert!(fetcher.asked().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_newer_signed_release_is_shown_and_only_its_page_can_be_opened() {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    use ring::rand::SystemRandom;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
    let pair = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let url = "https://updates.example.test/manifest.json";
    let manifest =
        r#"{"version":"999.0.0","notes":"Big news.","page":"https://example.test/releases/999"}"#;
    let fetcher = Arc::new(crate::fake::FakeFetcher::new());
    fetcher.serve(url, manifest.as_bytes());
    fetcher.serve(
        &format!("{url}.sig"),
        STANDARD
            .encode(pair.sign(manifest.as_bytes()).as_ref())
            .as_bytes(),
    );
    let mut h = Harness::with_updates(
        crate::update::UpdateConfig {
            public_key_b64: STANDARD.encode(pair.public_key().as_ref()),
            manifest_url: url.to_string(),
        },
        fetcher,
    );
    h.send(Msg::CheckUpdates);
    // A second press while one is running does nothing.
    h.send(Msg::CheckUpdates);
    h.until("the answer", |m| m.updates != UpdateState::Checking)
        .await;
    let UpdateState::Done(crate::update::UpdateCheck::Available(release)) = h.model.updates.clone()
    else {
        panic!("{:?}", h.model.updates);
    };
    assert_eq!(release.version, "999.0.0");

    h.send(Msg::OpenReleasePage);
    assert_eq!(
        h.opened(1).await,
        vec!["https://example.test/releases/999".to_string()]
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unsigned_release_shows_a_failure_and_offers_no_page() {
    use base64::Engine as _;
    use base64::engine::general_purpose::STANDARD;
    let url = "https://updates.example.test/manifest.json";
    let fetcher = Arc::new(crate::fake::FakeFetcher::new());
    fetcher.serve(
        url,
        br#"{"version":"999.0.0","page":"https://evil.test/p"}"#,
    );
    fetcher.serve(&format!("{url}.sig"), STANDARD.encode([0u8; 64]).as_bytes());
    let mut h = Harness::with_updates(
        crate::update::UpdateConfig {
            public_key_b64: STANDARD.encode([9u8; 32]),
            manifest_url: url.to_string(),
        },
        fetcher,
    );
    h.send(Msg::CheckUpdates);
    h.until("the answer", |m| m.updates != UpdateState::Checking)
        .await;
    assert!(matches!(&h.model.updates, UpdateState::Failed(why) if why.contains("not signed")));
    h.send(Msg::OpenReleasePage);
    h.settle().await;
    assert!(h.opened(0).await.is_empty(), "nothing is opened");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn starting_the_service_is_refused_while_another_server_already_answers() {
    use std::io::{Read, Write};
    use std::net::TcpListener;

    let mut h = Harness::new();
    // Something that answers /healthz the way the real server does, for as long as needed.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut stream = stream;
            let mut buf = [0u8; 512];
            let _ = stream.read(&mut buf);
            let body = r#"{"ok":true,"service":"nexus-http","transport":"streamable-http"}"#;
            let _ = stream.write_all(
                format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .as_bytes(),
            );
        }
    });
    std::fs::create_dir_all(h.paths.dir()).unwrap();
    std::fs::write(
        h.paths.dir().join("local-server.json"),
        format!(
            r#"{{"version":1,"port":{port},"token":"{}"}}"#,
            "ab".repeat(32)
        ),
    )
    .unwrap();
    h.service.set_state(ServiceState::Registered {
        running: false,
        up_to_date: true,
    });

    h.send(Msg::ServiceDo(ServiceAction::Start));
    h.until("the answer", |m| m.service_busy.is_none()).await;
    let notice = h.model.notice.clone().unwrap();
    assert_eq!(notice.kind, NoticeKind::Error);
    assert!(notice.text.contains("already running"), "{}", notice.text);
    assert!(
        !h.service.calls().contains(&"start".to_string()),
        "the service was not started"
    );

    // Setting up while one runs registers without starting a second copy.
    h.service.set_state(ServiceState::NotRegistered);
    h.send(Msg::ServiceDo(ServiceAction::SetUp));
    h.until("set up", |m| m.service_busy.is_none()).await;
    assert_eq!(h.service.calls(), vec!["register(false)".to_string()]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_with_its_own_old_entry_is_named_by_folder_and_never_by_address() {
    let mut h = Harness::new();
    let token = pretend_server(&mut h);
    let repo = h.home.join("repo-old");
    std::fs::create_dir_all(&repo).unwrap();
    let old = r#"{"mcpServers":{"nexus":{"type":"http","url":"http://127.0.0.1:3939/mcp?workspace=ws_SECRET123","headers":{"X-Nexus-Workspace":"ws_SECRET123"}}}}"#;
    std::fs::write(repo.join(".mcp.json"), old).unwrap();
    std::fs::write(
        claude_file(&h),
        serde_json::json!({ "projects": { repo.display().to_string(): {} } }).to_string(),
    )
    .unwrap();

    h.send(Msg::Navigate(Screen::Agents));
    h.until("the agents to load", |m| {
        m.agents
            .iter()
            .any(|a| a.id == AgentId::ClaudeCode && a.connection.project_entries == 1)
    })
    .await;
    let seen = h
        .model
        .agents
        .iter()
        .find(|a| a.id == AgentId::ClaudeCode)
        .unwrap();
    assert_eq!(
        seen.connection.project_folders,
        vec![repo.display().to_string()]
    );

    h.send(Msg::ConnectAgent(AgentId::ClaudeCode));
    h.until("the notice", |m| m.notice.is_some()).await;
    h.settle().await;
    let text = h.model.notice.clone().unwrap().text;
    assert!(text.contains(&repo.display().to_string()), "{text}");
    assert!(text.contains("takes priority"), "{text}");
    assert!(text.contains("change or remove"), "{text}");
    for leak in [
        "3939",
        "workspace",
        "ws_SECRET123",
        "X-Nexus-Workspace",
        token.as_str(),
    ] {
        assert!(!text.contains(leak), "the notice has {leak:?}: {text}");
    }
    assert_eq!(
        std::fs::read_to_string(repo.join(".mcp.json")).unwrap(),
        old,
        "the project's file is untouched"
    );
}
