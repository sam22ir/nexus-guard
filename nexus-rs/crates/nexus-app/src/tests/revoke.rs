//! Removing an account and asking its provider to revoke the sign-in: the keychain entry is
//! deleted first and never waits on a provider, the notice says plainly what happened, and
//! no message or effect carries a token.

use std::sync::Arc;
use std::time::Duration;

use nexus_auth::RevokeOutcome;
use nexus_core::policy::Mode;
use nexus_core::secrets::{MemorySecretStore, Secret, SecretError, SecretStore, secret_key};

use crate::backend::{Backend, run_effect};
use crate::hidden::Hidden;
use crate::model::*;
use crate::tests::harness::Harness;

fn notice(m: &Model) -> &Notice {
    m.notice.as_ref().expect("a notice")
}

fn key_of(h: &Harness, service: &str, label: &str) -> String {
    let store = h.store();
    let account = store
        .accounts()
        .iter()
        .find(|a| a.service == service && a.label == label)
        .unwrap()
        .clone();
    secret_key(service, &account.id)
}

/// Remove an account the way the panel does and wait for every answer.
async fn remove(h: &mut Harness, service: &str, label: &str) {
    h.send(Msg::AskRemove {
        service: service.to_string(),
        label: label.to_string(),
    });
    h.send(Msg::ConfirmRemove);
    h.until("the account to go", |m| {
        !m.accounts
            .iter()
            .any(|a| a.service == service && a.label == label)
    })
    .await;
    h.settle().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_revoked_sign_in_is_said_plainly_and_the_provider_was_asked_once() {
    let mut h = Harness::new();
    h.add_account("linear", "Work").await;
    let key = key_of(&h, "linear", "Work");
    remove(&mut h, "linear", "Work").await;

    assert!(
        h.secrets.get(&key).unwrap().is_none(),
        "the keychain entry is gone"
    );
    assert!(h.store().accounts().is_empty());
    assert_eq!(h.signin.revoked(), vec!["linear"]);
    let n = notice(&h.model);
    assert_eq!(n.kind, NoticeKind::Info);
    assert!(n.text.contains("Removed Work"), "{}", n.text);
    assert!(
        n.text.contains("Linear revoked it too") || n.text.contains("revoked it too"),
        "{}",
        n.text
    );
    assert!(n.link.is_none());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_answer_has_its_own_sentence() {
    let cases = [
        (RevokeOutcome::NotOffered, "no way to revoke it from here"),
        (RevokeOutcome::NoAnswer, "did not answer in time"),
        (RevokeOutcome::Refused, "from this computer only"),
    ];
    for (outcome, words) in cases {
        let mut h = Harness::new();
        h.add_account("linear", "Work").await;
        h.signin.set_revoke_outcome(outcome);
        remove(&mut h, "linear", "Work").await;
        let n = notice(&h.model);
        assert!(n.text.contains(words), "{outcome:?}: {}", n.text);
        assert!(
            n.text.contains("may still be valid"),
            "it says the sign-in may still work: {}",
            n.text
        );
        assert!(
            h.store().accounts().is_empty(),
            "removed whatever the provider said"
        );
    }
}

/// The account and its keychain entry are gone, and the panel says so, while the provider
/// has not answered (here: for thirty seconds).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_provider_that_never_answers_does_not_hold_up_the_removal() {
    let mut h = Harness::new();
    h.add_account("linear", "Work").await;
    let key = key_of(&h, "linear", "Work");
    h.signin.set_revoke_delay(Duration::from_secs(30));
    h.send(Msg::AskRemove {
        service: "linear".to_string(),
        label: "Work".to_string(),
    });
    h.send(Msg::ConfirmRemove);
    h.until("the account to go", |m| m.accounts.is_empty())
        .await;
    assert!(h.secrets.get(&key).unwrap().is_none());
    assert!(h.store().accounts().is_empty());
    let n = notice(&h.model);
    assert!(n.text.contains("Asking Linear to revoke"), "{}", n.text);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn github_gets_manual_steps_and_a_link_and_is_never_asked() {
    let mut h = Harness::new();
    h.add_account("github", "Personal").await;
    remove(&mut h, "github", "Personal").await;
    assert!(h.signin.revoked().is_empty(), "no revoke call for GitHub");
    let n = notice(&h.model).clone();
    assert!(n.text.contains("To revoke it at GitHub too"), "{}", n.text);
    assert!(n.text.contains(GITHUB_AUTHORIZED_APPS), "{}", n.text);
    let link = n.link.expect("a button");
    assert_eq!(link.url, GITHUB_AUTHORIZED_APPS);
    assert!(link.url.starts_with("https://github.com/settings/"));

    // Signing in opened GitHub's device page; the button opens one more page.
    let before = h.opener.opened.lock().unwrap().len();
    h.send(Msg::OpenNoticeLink);
    let opened = h.opened(before + 1).await;
    assert_eq!(opened.len(), before + 1);
    assert_eq!(opened.last().unwrap(), GITHUB_AUTHORIZED_APPS);
    // A notice without a link opens nothing.
    h.send(Msg::DismissNotice);
    h.send(Msg::OpenNoticeLink);
    h.settle().await;
    assert_eq!(h.opener.opened.lock().unwrap().len(), before + 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn supabase_is_asked_and_the_answer_is_not_offered() {
    // The real driver answers `NotOffered` for Supabase; the pretend one is told to.
    let mut h = Harness::new();
    h.add_account("supabase", "Work").await;
    h.signin.set_revoke_outcome(RevokeOutcome::NotOffered);
    remove(&mut h, "supabase", "Work").await;
    assert!(notice(&h.model).text.contains("no way to revoke"));
}

/// A keychain that refuses to delete: nothing is removed and no provider is asked.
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
async fn if_the_keychain_refuses_nothing_is_removed_and_nobody_is_asked() {
    let mut h = Harness::with_secrets(Arc::new(StuckKeychain(MemorySecretStore::new())));
    h.add_account("linear", "Work").await;
    h.send(Msg::AskRemove {
        service: "linear".to_string(),
        label: "Work".to_string(),
    });
    h.send(Msg::ConfirmRemove);
    h.until("an error", |m| {
        m.notice
            .as_ref()
            .is_some_and(|n| n.kind == NoticeKind::Error)
    })
    .await;
    h.settle().await;
    assert_eq!(h.store().accounts().len(), 1, "the account stays");
    assert!(h.signin.revoked().is_empty());
    assert!(notice(&h.model).text.contains("keychain is unavailable"));
}

/// A keychain that cannot be read but can delete: the account is removed, and the notice
/// says it was removed here only.
struct UnreadableKeychain(MemorySecretStore);

impl SecretStore for UnreadableKeychain {
    fn get(&self, _key: &str) -> Result<Option<Secret>, SecretError> {
        Err(SecretError::new("The system keychain is locked."))
    }
    fn set(&self, key: &str, value: &Secret) -> Result<(), SecretError> {
        self.0.set(key, value)
    }
    fn delete(&self, key: &str) -> Result<(), SecretError> {
        self.0.delete(key)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn if_the_sign_in_cannot_be_read_the_account_is_still_removed_here_only() {
    let mut h = Harness::with_secrets(Arc::new(UnreadableKeychain(MemorySecretStore::new())));
    h.add_account("linear", "Work").await;
    remove(&mut h, "linear", "Work").await;
    assert!(h.store().accounts().is_empty());
    assert!(h.signin.revoked().is_empty(), "nothing to send");
    assert!(
        notice(&h.model).text.contains("from this computer only"),
        "{}",
        notice(&h.model).text
    );
}

/// Two people clicking, or a message arriving twice: a ticket is used once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_ticket_is_used_once() {
    let mut h = Harness::new();
    h.add_account("linear", "Work").await;
    let revocation = h.backend.remove_account("linear", "Work").unwrap();
    let Revocation::Ask(ticket) = revocation else {
        panic!("expected a ticket, got {revocation:?}");
    };
    let backend = h.backend.clone();
    let first = backend
        .clone()
        .revoke(vec![("Work".to_string(), ticket)])
        .await;
    let second = backend.revoke(vec![("Work".to_string(), ticket)]).await;
    assert_eq!(first, vec![("Work".to_string(), RevokeResult::Revoked)]);
    assert_eq!(second, vec![("Work".to_string(), RevokeResult::OnlyHere)]);
    assert_eq!(h.signin.revoked(), vec!["linear"], "asked once");
}

/// Nothing the panel passes around holds a token: the ticket is a number, and the saved
/// sign-in stays inside the backend.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn no_message_or_effect_carries_the_sign_in() {
    let mut h = Harness::new();
    h.add_account("linear", "Work").await;
    let key = key_of(&h, "linear", "Work");
    let saved = h.secrets.get(&key).unwrap().unwrap();
    let token = saved.expose().to_string();
    assert!(token.contains("fake-access-token"));

    let backend: Arc<dyn Backend> = h.backend.clone();
    let removed = run_effect(
        backend.clone(),
        Effect::RemoveAccount {
            service: "linear".to_string(),
            label: "Work".to_string(),
        },
    )
    .await
    .unwrap();
    let Msg::Removed {
        result: Ok(Revocation::Ask(ticket)),
        ..
    } = &removed
    else {
        panic!("expected a ticket: {removed:?}");
    };
    let effect = Effect::Revoke {
        service_name: "Linear".to_string(),
        tickets: vec![("Work".to_string(), *ticket)],
    };
    let revoked = run_effect(backend, effect.clone()).await.unwrap();
    let text = format!("{removed:?} {effect:?} {revoked:?}");
    for secret in ["fake-access-token", "fake-refresh-token", &token] {
        assert!(!text.contains(secret), "{secret} leaked: {text}");
    }
    assert!(h.secrets.get(&key).unwrap().is_none());
}

// ---- the model on its own -------------------------------------------------------------

fn model_with_account() -> Model {
    let mut m = Model::new(
        "/tmp/nexus".to_string(),
        vec![],
        crate::prefs::Prefs::default(),
    );
    m.accounts = vec![nexus_core::accounts::Account {
        id: "acc_1".to_string(),
        service: "linear".to_string(),
        label: "Work".to_string(),
        mode: Mode::ReadOnly,
    }];
    m
}

#[test]
fn removed_asks_the_provider_after_the_account_is_already_gone_from_the_screen() {
    let mut m = model_with_account();
    let effects = update(
        &mut m,
        Msg::Removed {
            service: "linear".to_string(),
            label: "Work".to_string(),
            result: Ok(Revocation::Ask(7)),
        },
        0,
    );
    assert!(m.accounts.is_empty(), "already off the screen");
    assert_eq!(
        effects,
        vec![Effect::Revoke {
            service_name: "linear".to_string(),
            tickets: vec![("Work".to_string(), 7)],
        }]
    );
}

#[test]
fn a_settled_removal_asks_nobody() {
    let mut m = model_with_account();
    let effects = update(
        &mut m,
        Msg::Removed {
            service: "linear".to_string(),
            label: "Work".to_string(),
            result: Ok(Revocation::Settled(RevokeResult::OnlyHere)),
        },
        0,
    );
    assert!(effects.is_empty());
    assert!(m.notice.unwrap().text.contains("from this computer only"));
}

#[test]
fn several_accounts_get_one_plain_notice() {
    let mut m = model_with_account();
    update(
        &mut m,
        Msg::Revoked {
            service_name: "Acme".to_string(),
            results: vec![
                ("Work".to_string(), RevokeResult::Revoked),
                ("Home".to_string(), RevokeResult::NoAnswer),
            ],
        },
        0,
    );
    let text = m.notice.unwrap().text;
    assert!(text.contains("Removed 2 accounts"), "{text}");
    assert!(text.contains("revoked 1 of their sign-ins"), "{text}");
    assert!(text.contains("may still be valid"), "{text}");
}

#[test]
fn the_notice_link_opens_only_what_the_notice_carries() {
    let mut m = model_with_account();
    update(
        &mut m,
        Msg::Revoked {
            service_name: "GitHub".to_string(),
            results: vec![("Me".to_string(), RevokeResult::GithubManual)],
        },
        0,
    );
    assert_eq!(
        update(&mut m, Msg::OpenNoticeLink, 0),
        vec![Effect::OpenUrl(Hidden::new(GITHUB_AUTHORIZED_APPS))]
    );
    update(&mut m, Msg::DismissNotice, 0);
    assert!(update(&mut m, Msg::OpenNoticeLink, 0).is_empty());
}
