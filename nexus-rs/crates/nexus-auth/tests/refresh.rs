//! Renewing a sign-in: the provider's answers, and the gateway's refresher (when it acts,
//! what it saves, and that two calls at once refresh once).

mod common;

use std::sync::Arc;

use common::*;
use nexus_auth::{AuthClient, AuthError, TokenRefresher, TokenSet, now_secs};
use nexus_core::gateway::{CredentialRefresher, RefreshOutcome, RefreshReason, RefreshRequest};
use nexus_core::secrets::{MemorySecretStore, Secret, SecretError, SecretStore};
use serde_json::{Value, json};
use tokio::runtime::Handle;

const KEY: &str = "account:linear:acc_test";

/// A stored record for the fake provider, with a refresh token it knows.
fn record(fake: &Fake, refresh: Option<&str>, expires_at: Option<u64>) -> Secret {
    let mut value = json!({
        "access_token": "at-SECRET-old",
        "token_endpoint": format!("{}/token", fake.origin()),
        "client_id": "client-abc",
        "auth_method": "none",
        "resource": format!("{}/mcp", fake.origin()),
        "scope": "read",
    });
    if let Some(refresh) = refresh {
        value["refresh_token"] = json!(refresh);
    }
    if let Some(at) = expires_at {
        value["expires_at"] = json!(at);
    }
    Secret::new(value.to_string())
}

fn refresher(fake: &Fake) -> Arc<TokenRefresher> {
    Arc::new(TokenRefresher::with_client(
        Handle::current(),
        fake.client(),
    ))
}

/// Run the refresher on a blocking thread, as the gateway does.
async fn ask(
    refresher: &Arc<TokenRefresher>,
    fake: &Fake,
    store: &MemorySecretStore,
    current: &Secret,
    reason: RefreshReason,
) -> RefreshOutcome {
    let (refresher, store, current) = (refresher.clone(), store.clone(), current.clone());
    let service = fake.service("linear");
    tokio::task::spawn_blocking(move || {
        refresher.refresh(&RefreshRequest {
            service: &service,
            key: KEY,
            secrets: &store,
            current: &current,
            reason,
        })
    })
    .await
    .unwrap()
}

fn token_of(secret: &Secret) -> String {
    let v: Value = serde_json::from_str(secret.expose()).unwrap();
    v["access_token"].as_str().unwrap().to_string()
}

// ---- the provider's answers ---------------------------------------------------------

#[tokio::test]
async fn a_refresh_rotates_the_tokens_and_keeps_the_client() {
    let fake = Fake::start().await;
    plant_refresh_token(&fake, "rt-SECRET-seed");
    let client = fake.client();
    let old = TokenSet::from_secret(&record(&fake, Some("rt-SECRET-seed"), Some(10))).unwrap();
    let renewed = client
        .refresh(&fake.service("linear"), &old)
        .await
        .ok()
        .unwrap();
    let renewed: Value = serde_json::from_str(renewed.to_secret().expose()).unwrap();
    assert_ne!(renewed["access_token"], "at-SECRET-old");
    assert_ne!(renewed["refresh_token"], "rt-SECRET-seed");
    assert_eq!(renewed["client_id"], "client-abc");
    assert_eq!(
        renewed["token_endpoint"],
        format!("{}/token", fake.origin())
    );
    assert_eq!(renewed["resource"], format!("{}/mcp", fake.origin()));
    assert!(renewed["expires_at"].as_u64().unwrap() > now_secs() + 3000);
    // The old refresh token is single use.
    assert_eq!(
        err(client.refresh(&fake.service("linear"), &old).await),
        AuthError::Rejected
    );
}

#[tokio::test]
async fn a_refused_grant_is_rejected_and_other_failures_are_not() {
    let client_for = |fake: &Fake| fake.client();
    for mode in [RefreshMode::InvalidGrant, RefreshMode::GithubStyleBad] {
        let fake = Fake::start().await;
        fake.configure(|c| c.refresh_mode = mode.clone());
        let tokens = TokenSet::from_secret(&record(&fake, Some("rt-SECRET-seed"), None)).unwrap();
        assert_eq!(
            err(client_for(&fake)
                .refresh(&fake.service("linear"), &tokens)
                .await),
            AuthError::Rejected
        );
    }
    let fake = Fake::start().await;
    fake.configure(|c| c.refresh_mode = RefreshMode::ServerError);
    let tokens = TokenSet::from_secret(&record(&fake, Some("rt-SECRET-seed"), None)).unwrap();
    let error = err(client_for(&fake)
        .refresh(&fake.service("linear"), &tokens)
        .await);
    assert!(
        matches!(error, AuthError::Provider(_)),
        "a server error is not a revoked sign-in: {error}"
    );
    assert!(!error.to_string().contains("SECRET"));

    let bare = TokenSet::from_secret(&record(&fake, None, None)).unwrap();
    let error = err(client_for(&fake)
        .refresh(&fake.service("linear"), &bare)
        .await);
    assert!(matches!(error, AuthError::NotSupported(_)));
}

// ---- the gateway's refresher --------------------------------------------------------

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn nothing_to_renew_is_unchanged_and_contacts_nothing() {
    let fake = Fake::start().await;
    let r = refresher(&fake);
    let store = MemorySecretStore::new();
    let soon = Some(now_secs() + 10);
    let far = Some(now_secs() + 3600);
    for (current, reason) in [
        (
            Secret::new("ghp_bareTokenValue1234"),
            RefreshReason::Rejected,
        ), // a bare key
        (Secret::new("not even a token"), RefreshReason::Due),
        (record(&fake, None, soon), RefreshReason::Due), // due, but no refresh token
        (record(&fake, None, soon), RefreshReason::Rejected),
        (
            record(&fake, Some("rt-SECRET-seed"), far),
            RefreshReason::Due,
        ), // not due
        (
            record(&fake, Some("rt-SECRET-seed"), None),
            RefreshReason::Due,
        ), // never expires
    ] {
        let outcome = ask(&r, &fake, &store, &current, reason).await;
        assert!(
            matches!(outcome, RefreshOutcome::Unchanged),
            "{reason:?}: {outcome:?}"
        );
    }
    assert!(fake.hits("/token").is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_due_or_rejected_credential_is_renewed_and_saved() {
    for (expires_at, reason) in [
        (Some(now_secs() + 10), RefreshReason::Due),
        (Some(now_secs() + 3600), RefreshReason::Rejected),
        (None, RefreshReason::Rejected),
    ] {
        let fake = Fake::start().await;
        plant_refresh_token(&fake, "rt-SECRET-seed");
        let r = refresher(&fake);
        let store = MemorySecretStore::new();
        let current = record(&fake, Some("rt-SECRET-seed"), expires_at);
        store.set(KEY, &current).unwrap();
        let outcome = ask(&r, &fake, &store, &current, reason).await;
        let RefreshOutcome::Renewed(new) = outcome else {
            panic!("expected a renewal for {reason:?}");
        };
        assert_ne!(token_of(&new), "at-SECRET-old");
        assert_eq!(
            store.get(KEY).unwrap().unwrap().expose(),
            new.expose(),
            "saved first"
        );
        assert_eq!(fake.hits("/token").len(), 1);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_refresh_token_is_revoked_and_a_server_error_is_a_failure() {
    let fake = Fake::start().await;
    let r = refresher(&fake);
    let store = MemorySecretStore::new();
    let current = record(&fake, Some("rt-SECRET-seed"), Some(now_secs() + 10));
    store.set(KEY, &current).unwrap();

    fake.configure(|c| c.refresh_mode = RefreshMode::InvalidGrant);
    assert!(matches!(
        ask(&r, &fake, &store, &current, RefreshReason::Rejected).await,
        RefreshOutcome::Revoked
    ));
    fake.configure(|c| c.refresh_mode = RefreshMode::ServerError);
    let outcome = ask(&r, &fake, &store, &current, RefreshReason::Rejected).await;
    let RefreshOutcome::Failed(message) = outcome else {
        panic!("expected a failure, got {outcome:?}");
    };
    assert!(!message.contains("SECRET"), "{message}");
    assert_eq!(
        store.get(KEY).unwrap().unwrap().expose(),
        current.expose(),
        "nothing changed"
    );
}

/// If another call already renewed the credential, the stored one is newer than the
/// caller's: use it, and do not spend the refresh token a second time.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_credential_renewed_by_another_call_is_used_not_refreshed_again() {
    let fake = Fake::start().await;
    let r = refresher(&fake);
    let store = MemorySecretStore::new();
    let stale = record(&fake, Some("rt-SECRET-seed"), Some(now_secs() + 10));
    let newer = Secret::new(
        json!({"access_token": "at-SECRET-newer", "refresh_token": "rt-SECRET-newer",
               "token_endpoint": format!("{}/token", fake.origin()), "client_id": "client-abc"})
        .to_string(),
    );
    store.set(KEY, &newer).unwrap();
    let outcome = ask(&r, &fake, &store, &stale, RefreshReason::Rejected).await;
    let RefreshOutcome::Renewed(used) = outcome else {
        panic!("expected the stored credential, got {outcome:?}");
    };
    assert_eq!(token_of(&used), "at-SECRET-newer");
    assert!(fake.hits("/token").is_empty());
}

/// Two calls hit a 401 together: one refreshes, the other waits for it and uses the result.
/// Without the lock the second would spend the same (rotating) refresh token and fail.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_simultaneous_refreshes_refresh_once() {
    let fake = Fake::start().await;
    plant_refresh_token(&fake, "rt-SECRET-seed");
    let r = refresher(&fake);
    let store = MemorySecretStore::new();
    let current = record(&fake, Some("rt-SECRET-seed"), Some(now_secs() + 10));
    store.set(KEY, &current).unwrap();
    let (a, b) = tokio::join!(
        ask(&r, &fake, &store, &current, RefreshReason::Rejected),
        ask(&r, &fake, &store, &current, RefreshReason::Rejected)
    );
    let (RefreshOutcome::Renewed(a), RefreshOutcome::Renewed(b)) = (a, b) else {
        panic!("both calls should have a renewed credential");
    };
    assert_eq!(token_of(&a), token_of(&b), "the same renewal");
    assert_eq!(fake.hits("/token").len(), 1, "one refresh at the provider");
}

/// A renewal that cannot be saved is not reported as a success.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_renewal_that_cannot_be_saved_is_a_failure() {
    struct ReadOnlyStore(MemorySecretStore);
    impl SecretStore for ReadOnlyStore {
        fn get(&self, key: &str) -> Result<Option<Secret>, SecretError> {
            self.0.get(key)
        }
        fn set(&self, _: &str, _: &Secret) -> Result<(), SecretError> {
            Err(SecretError::new("The system keychain is unavailable."))
        }
        fn delete(&self, key: &str) -> Result<(), SecretError> {
            self.0.delete(key)
        }
    }
    let fake = Fake::start().await;
    plant_refresh_token(&fake, "rt-SECRET-seed");
    let r = refresher(&fake);
    let current = record(&fake, Some("rt-SECRET-seed"), Some(now_secs() + 10));
    let store = ReadOnlyStore(MemorySecretStore::new());
    store.0.set(KEY, &current).unwrap();
    let service = fake.service("linear");
    let outcome = tokio::task::spawn_blocking(move || {
        r.refresh(&RefreshRequest {
            service: &service,
            key: KEY,
            secrets: &store,
            current: &current,
            reason: RefreshReason::Rejected,
        })
    })
    .await
    .unwrap();
    assert!(matches!(outcome, RefreshOutcome::Failed(m) if m.contains("keychain")));
}

#[test]
fn the_production_refresher_builds() {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    assert!(TokenRefresher::new(runtime.handle().clone()).is_ok());
    assert!(AuthClient::new().is_ok());
}
