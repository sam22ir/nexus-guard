//! Putting a finished sign-in into the account list and the keychain.

mod common;

use common::*;
use nexus_auth::{AccountTarget, AuthError, finish_sign_in};
use nexus_core::accounts::AccountStore;
use nexus_core::catalog::Catalog;
use nexus_core::config_dir::ConfigPaths;
use nexus_core::policy::Mode;
use nexus_core::secrets::{MemorySecretStore, Secret, SecretError, SecretStore, secret_key};

struct Setup {
    _dir: tempfile::TempDir,
    paths: ConfigPaths,
    catalog: Catalog,
    secrets: MemorySecretStore,
    fake: Fake,
}

async fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    Setup {
        paths: ConfigPaths::new(dir.path().join("nexus-guard")),
        _dir: dir,
        catalog: Catalog::builtin(),
        secrets: MemorySecretStore::new(),
        fake: Fake::start().await,
    }
}

impl Setup {
    async fn signed_in(&self) -> nexus_auth::SignedIn {
        full_sign_in(
            &self.fake,
            &self.fake.client(),
            &self.fake.service("linear"),
        )
        .await
    }
}

#[tokio::test]
async fn a_new_account_is_added_read_only_with_its_credential_under_the_account_key() {
    let s = setup().await;
    let mut store = AccountStore::open(&s.paths).unwrap();
    store.check_new(&s.catalog, "linear", "work").unwrap();
    let account = finish_sign_in(
        &mut store,
        &s.catalog,
        &s.secrets,
        s.signed_in().await,
        AccountTarget::New { label: "work" },
    )
    .unwrap();
    assert_eq!(account.mode, Mode::ReadOnly);
    assert!(account.id.starts_with("acc_"));
    assert!(
        s.secrets
            .get(&secret_key("linear", &account.id))
            .unwrap()
            .is_some()
    );
    // It is in the file, not just in memory.
    let reopened = AccountStore::open(&s.paths).unwrap();
    assert_eq!(reopened.accounts().len(), 1);
    assert_eq!(reopened.accounts()[0].label, "work");
}

/// The app asks first, so a taken name is found out before the user signs in; and if it
/// is taken anyway nothing is overwritten.
#[tokio::test]
async fn a_taken_label_is_caught_before_sign_in_and_again_when_saving() {
    let s = setup().await;
    let mut store = AccountStore::open(&s.paths).unwrap();
    let first = finish_sign_in(
        &mut store,
        &s.catalog,
        &s.secrets,
        s.signed_in().await,
        AccountTarget::New { label: "Work" },
    )
    .unwrap();
    assert!(
        store.check_new(&s.catalog, "linear", "work").is_err(),
        "case-insensitive"
    );
    assert!(store.check_new(&s.catalog, "linear", "").is_err());
    assert!(store.check_new(&s.catalog, "nope", "x").is_err());
    store.check_new(&s.catalog, "linear", "personal").unwrap();

    let before = s
        .secrets
        .get(&secret_key("linear", &first.id))
        .unwrap()
        .unwrap();
    let error = err(finish_sign_in(
        &mut store,
        &s.catalog,
        &s.secrets,
        s.signed_in().await,
        AccountTarget::New { label: "work" },
    ));
    assert!(matches!(error, AuthError::Store(_)), "{error}");
    assert_eq!(store.accounts().len(), 1);
    let after = s
        .secrets
        .get(&secret_key("linear", &first.id))
        .unwrap()
        .unwrap();
    assert_eq!(before.expose(), after.expose());
}

/// A keychain that refuses leaves no account behind that has no credential.
#[tokio::test]
async fn a_keychain_failure_leaves_no_account_behind() {
    struct Refusing;
    impl SecretStore for Refusing {
        fn get(&self, _: &str) -> Result<Option<Secret>, SecretError> {
            Ok(None)
        }
        fn set(&self, _: &str, _: &Secret) -> Result<(), SecretError> {
            Err(SecretError::new("The system keychain is unavailable."))
        }
        fn delete(&self, _: &str) -> Result<(), SecretError> {
            Ok(())
        }
    }
    let s = setup().await;
    let mut store = AccountStore::open(&s.paths).unwrap();
    let error = err(finish_sign_in(
        &mut store,
        &s.catalog,
        &Refusing,
        s.signed_in().await,
        AccountTarget::New { label: "work" },
    ));
    assert!(error.to_string().contains("keychain"), "{error}");
    assert!(store.accounts().is_empty());
    assert!(AccountStore::open(&s.paths).unwrap().accounts().is_empty());
}

/// "Sign in again" after a `revoked` answer: the credential is replaced, and the account
/// keeps its id, label and mode.
#[tokio::test]
async fn signing_in_again_replaces_the_credential_and_keeps_the_account() {
    let s = setup().await;
    let mut store = AccountStore::open(&s.paths).unwrap();
    let account = finish_sign_in(
        &mut store,
        &s.catalog,
        &s.secrets,
        s.signed_in().await,
        AccountTarget::New { label: "work" },
    )
    .unwrap();
    store.set_mode("linear", "work", Mode::SafeWrites).unwrap();
    let key = secret_key("linear", &account.id);
    let before = s.secrets.get(&key).unwrap().unwrap().expose().to_string();

    let again = finish_sign_in(
        &mut store,
        &s.catalog,
        &s.secrets,
        s.signed_in().await,
        AccountTarget::Existing { label: "WORK" },
    )
    .unwrap();
    assert_eq!(again.id, account.id);
    assert_eq!(store.accounts().len(), 1);
    assert_ne!(s.secrets.get(&key).unwrap().unwrap().expose(), before);
    assert_eq!(
        AccountStore::open(&s.paths).unwrap().accounts()[0].mode,
        Mode::SafeWrites
    );

    let missing = err(finish_sign_in(
        &mut store,
        &s.catalog,
        &s.secrets,
        s.signed_in().await,
        AccountTarget::Existing { label: "nobody" },
    ));
    assert!(matches!(missing, AuthError::Store(_)));
    assert_eq!(store.accounts().len(), 1, "nothing was added");
}
