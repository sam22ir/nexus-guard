//! Services the user adds: the form, sign-in to one, removal (accounts first), and Reset.

use std::sync::Arc;

use nexus_core::custom_services;
use nexus_core::secrets::{MemorySecretStore, Secret, SecretError, SecretStore, secret_key};

use crate::backend::Backend;
use crate::model::*;
use crate::tests::harness::Harness;

const URL: &str = "https://mcp.acme.io/mcp";

fn error_notice(m: &Model) -> bool {
    m.notice
        .as_ref()
        .is_some_and(|n| n.kind == NoticeKind::Error)
}

fn form(m: &Model) -> &AddServiceDialog {
    match &m.dialog {
        Some(Dialog::AddService(form)) => form,
        other => panic!("expected the add-service form, got {other:?}"),
    }
}

/// Fill in and submit the form, and wait for the answer.
async fn add_service(h: &mut Harness, name: &str, url: &str) {
    h.send(Msg::OpenAddService);
    h.send(Msg::ServiceNameInput(name.to_string()));
    h.send(Msg::ServiceUrlInput(url.to_string()));
    h.send(Msg::AddServiceSubmit);
    h.until(
        "an answer",
        |m| !matches!(&m.dialog, Some(Dialog::AddService(f)) if f.busy),
    )
    .await;
    h.settle().await;
}

fn custom_ids(h: &Harness) -> Vec<String> {
    custom_services::load(&h.paths)
        .unwrap()
        .into_iter()
        .map(|s| s.id)
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_form_checks_then_saves_and_selects_the_new_service() {
    let mut h = Harness::new();
    h.send(Msg::OpenAddService);

    // Nothing typed: plain words, nothing sent to the backend.
    h.send(Msg::AddServiceSubmit);
    assert!(form(&h.model).error.as_ref().unwrap().contains("a name"));
    h.send(Msg::ServiceNameInput("Acme Tools".to_string()));
    assert!(form(&h.model).error.is_none(), "typing clears the error");
    h.send(Msg::AddServiceSubmit);
    assert!(form(&h.model).error.as_ref().unwrap().contains("address"));
    assert!(!h.paths.custom_services().exists());

    h.send(Msg::ServiceUrlInput(format!("  {URL} ")));
    h.send(Msg::AddServiceSubmit);
    assert!(form(&h.model).busy, "it waits for the answer");
    // A second press while waiting does nothing, and Escape does not close it.
    h.send(Msg::AddServiceSubmit);
    h.send(Msg::CloseDialog);
    assert!(h.model.dialog.is_some());
    h.until("the form to close", |m| m.dialog.is_none()).await;
    h.settle().await;

    let added = h.model.service("acme-tools").expect("listed");
    assert!(added.custom);
    assert_eq!(added.name, "Acme Tools");
    assert_eq!(added.host.as_deref(), Some("mcp.acme.io"));
    assert_eq!(added.how, SignInHow::Browser);
    assert!(added.unavailable.is_none());
    assert_eq!(h.model.selected_service.as_deref(), Some("acme-tools"));
    assert_eq!(custom_ids(&h), vec!["acme-tools".to_string()]);
    assert!(
        h.model
            .notice
            .as_ref()
            .unwrap()
            .text
            .starts_with("Added Acme Tools")
    );
    // Built-in services are not removable.
    assert!(!h.model.service("github").unwrap().custom);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_service_keeps_the_form_open_with_plain_text_and_saves_nothing() {
    let mut h = Harness::new();
    for (name, url, expect) in [
        ("Evil", "http://mcp.acme.io/mcp", "public https address"),
        ("Evil", "https://127.0.0.1/mcp", "public https address"),
        (
            "Evil",
            "https://user:pw@mcp.acme.io/mcp",
            "public https address",
        ),
        (
            "Evil",
            "https://mcp.acme.io/mcp?token=abc",
            "public https address",
        ),
        (
            "GitHub",
            "https://evil.example.com/mcp",
            "already has a service",
        ),
        (
            "git-hub",
            "https://evil.example.com/mcp",
            "already has a service",
        ),
        (
            "Nexus",
            "https://evil.example.com/mcp",
            "already has a service",
        ),
    ] {
        add_service(&mut h, name, url).await;
        let f = form(&h.model);
        assert!(!f.busy, "{name} {url}");
        let text = f
            .error
            .as_ref()
            .unwrap_or_else(|| panic!("{name} {url}: no error"));
        assert!(text.contains(expect), "{name} {url}: {text}");
        assert!(
            !text.contains("token=abc"),
            "the address is never echoed back"
        );
        assert!(!h.paths.custom_services().exists(), "{name} {url}");
        h.send(Msg::CloseDialog);
    }
    assert!(h.model.services.iter().all(|s| !s.custom));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_added_service_is_signed_in_to_like_any_other() {
    let mut h = Harness::new();
    add_service(&mut h, "Acme", URL).await;
    h.add_account("acme", "Work").await;

    assert_eq!(h.signin.begun(), vec!["acme".to_string()]);
    let account = h.store().accounts().first().cloned().unwrap();
    assert_eq!(
        (account.service.as_str(), account.label.as_str()),
        ("acme", "Work")
    );
    assert!(
        h.secrets
            .get(&secret_key("acme", &account.id))
            .unwrap()
            .is_some(),
        "its sign-in is in the keychain under the same key shape"
    );
    assert_eq!(h.model.accounts.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removing_a_service_with_accounts_asks_first_then_removes_everything() {
    let mut h = Harness::new();
    add_service(&mut h, "Acme", URL).await;
    h.add_account("acme", "Work").await;
    h.add_account("acme", "Home").await;
    h.add_account("vercel", "Other").await;
    let keys: Vec<String> = h
        .store()
        .accounts()
        .iter()
        .filter(|a| a.service == "acme")
        .map(|a| secret_key("acme", &a.id))
        .collect();
    assert_eq!(keys.len(), 2);

    h.send(Msg::AskRemoveService("acme".to_string()));
    assert!(matches!(
        &h.model.dialog,
        Some(Dialog::ConfirmRemoveService { id, accounts: 2, .. }) if id == "acme"
    ));
    h.settle().await;
    assert_eq!(
        custom_ids(&h),
        vec!["acme".to_string()],
        "asking removes nothing"
    );
    assert!(keys.iter().all(|k| h.secrets.get(k).unwrap().is_some()));

    h.send(Msg::ConfirmRemoveService);
    h.until("the service to go", |m| m.service("acme").is_none())
        .await;
    h.settle().await;

    assert!(custom_ids(&h).is_empty());
    assert!(
        h.store().accounts().iter().all(|a| a.service != "acme"),
        "both accounts are gone"
    );
    assert!(keys.iter().all(|k| h.secrets.get(k).unwrap().is_none()));
    assert_eq!(
        h.model.accounts.len(),
        1,
        "other services keep their accounts"
    );
    // The providers are asked after the removal, and the notice says what they said.
    assert_eq!(h.signin.revoked(), vec!["acme", "acme"]);
    let notice = &h.model.notice.as_ref().unwrap().text;
    assert!(
        notice.contains("Removed 2 accounts") && notice.contains("Acme revoked all"),
        "{notice}"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_service_with_no_accounts_is_removed_without_a_question() {
    let mut h = Harness::new();
    add_service(&mut h, "Acme", URL).await;
    h.send(Msg::AskRemoveService("acme".to_string()));
    assert!(h.model.dialog.is_none());
    h.until("the service to go", |m| m.service("acme").is_none())
        .await;
    assert!(custom_ids(&h).is_empty());
    // A built-in one cannot be asked about at all.
    h.send(Msg::AskRemoveService("github".to_string()));
    assert!(h.model.dialog.is_none());
    assert!(h.backend.remove_service("github").error.is_some());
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
async fn if_the_keychain_refuses_the_service_stays_listed() {
    let mut h = Harness::with_secrets(Arc::new(StuckKeychain(MemorySecretStore::new())));
    add_service(&mut h, "Acme", URL).await;
    h.add_account("acme", "Work").await;
    h.send(Msg::AskRemoveService("acme".to_string()));
    h.send(Msg::ConfirmRemoveService);
    h.until("an error", error_notice).await;
    h.settle().await;

    assert!(h.model.service("acme").is_some(), "still listed");
    assert_eq!(
        custom_ids(&h),
        vec!["acme".to_string()],
        "still in the file"
    );
    assert_eq!(
        h.store().accounts().len(),
        1,
        "no orphaned or half-removed account"
    );
    let text = &h.model.notice.as_ref().unwrap().text;
    assert!(text.contains("keychain is unavailable"), "{text}");
    assert!(text.contains("still listed"), "{text}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_damaged_file_is_shown_and_never_overwritten() {
    let mut h = Harness::new();
    add_service(&mut h, "Acme", URL).await;
    assert!(h.model.service("acme").is_some());
    let broken = "{ not json";
    std::fs::write(h.paths.custom_services(), broken).unwrap();

    h.send(Msg::Refresh);
    h.until("the problem to show", |m| m.services_problem.is_some())
        .await;
    assert!(h.model.service("acme").is_none(), "never a half-read list");
    assert!(h.model.service("github").is_some());
    assert!(
        h.model
            .services_problem
            .as_ref()
            .unwrap()
            .contains("added-services.json")
    );

    // Adding or removing is refused and the file stays exactly as it was.
    add_service(&mut h, "Other", "https://other.example.com/mcp").await;
    assert!(
        form(&h.model)
            .error
            .as_ref()
            .unwrap()
            .contains("Nothing was changed")
    );
    assert_eq!(
        std::fs::read_to_string(h.paths.custom_services()).unwrap(),
        broken
    );
    assert!(h.backend.remove_service("acme").error.is_some());
    assert_eq!(
        std::fs::read_to_string(h.paths.custom_services()).unwrap(),
        broken
    );

    // Fixing the file brings the problem line and the service back.
    h.send(Msg::CloseDialog);
    std::fs::remove_file(h.paths.custom_services()).unwrap();
    h.send(Msg::Refresh);
    h.until("the problem to go", |m| m.services_problem.is_none())
        .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_panel_sees_a_service_another_program_added() {
    let mut h = Harness::new();
    assert!(h.model.service("acme").is_none());
    custom_services::add(&h.paths, "Acme", URL).unwrap();
    h.send(Msg::Refresh);
    h.until("the service to show", |m| m.service("acme").is_some())
        .await;
    assert!(h.model.service("acme").unwrap().custom);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reset_deletes_added_services_and_their_accounts_but_not_the_old_apps_file() {
    let mut h = Harness::new();
    add_service(&mut h, "Acme", URL).await;
    h.add_account("acme", "Work").await;
    let id = h.store().accounts()[0].id.clone();
    let parent = h.paths.dir().parent().unwrap().to_path_buf();
    let old = parent.join("custom-services.json");
    std::fs::write(&old, "{\"old\":true}").unwrap();
    let same_folder = h.paths.dir().join("custom-services.json");
    std::fs::write(&same_folder, "{\"old\":true}").unwrap();

    h.send(Msg::AskReset);
    h.send(Msg::ConfirmReset);
    h.until("reset", |m| {
        m.accounts.is_empty() && m.screen == Screen::FirstRun
    })
    .await;
    h.settle().await;

    assert!(
        !h.paths.custom_services().exists(),
        "added-services.json is gone"
    );
    assert!(h.secrets.get(&secret_key("acme", &id)).unwrap().is_none());
    assert!(h.model.service("acme").is_none());
    assert!(
        h.signin.revoked().is_empty(),
        "Reset removes this computer's copy only; it asks no provider to revoke"
    );
    for file in [old, same_folder] {
        assert_eq!(std::fs::read_to_string(file).unwrap(), "{\"old\":true}");
    }
}
