//! Secret storage: key format, the in-memory fake, redaction, and the OS keychain.

use nexus_core::secrets::{KeyringSecretStore, MemorySecretStore, Secret, SecretStore, secret_key};

/// Node: NEW (plan: "Keychain key `account:<service>:<account_id>`").
#[test]
fn the_keychain_key_is_account_service_id() {
    assert_eq!(secret_key("linear", "acc_0123"), "account:linear:acc_0123");
    assert_eq!(secret_key("github", "acc_ff"), "account:github:acc_ff");
}

#[test]
fn the_memory_store_round_trips_overwrites_and_deletes() {
    let store = MemorySecretStore::new();
    assert!(store.get("k").unwrap().is_none());
    store.set("k", &Secret::new("one")).unwrap();
    assert_eq!(store.get("k").unwrap().unwrap().expose(), "one");
    store.set("k", &Secret::new("two")).unwrap();
    assert_eq!(store.get("k").unwrap().unwrap().expose(), "two");
    store.delete("k").unwrap();
    assert!(store.get("k").unwrap().is_none());
    store.delete("k").unwrap(); // deleting what is not there is fine
}

#[test]
fn clones_of_the_memory_store_share_their_contents() {
    let a = MemorySecretStore::new();
    let b = a.clone();
    a.set("k", &Secret::new("v")).unwrap();
    assert_eq!(b.get("k").unwrap().unwrap().expose(), "v");
}

/// Node: NEW (plan: "remove `Debug` from token structs").
#[test]
fn a_secret_never_shows_in_debug_output() {
    let secret = Secret::new("sk-live-super-secret-value");
    assert!(!format!("{secret:?}").contains("sk-live"));
    assert!(format!("{secret:?}").contains("redacted"));
    let store = MemorySecretStore::new();
    store.set("account:linear:acc_1", &secret).unwrap();
    let shown = format!("{store:?}");
    assert!(!shown.contains("sk-live"), "{shown}");
    let store = KeyringSecretStore::with_service("nexus-core-test");
    assert!(!format!("{store:?}").contains("sk-live"));
    #[derive(Debug)]
    struct Holder {
        _inner: Secret,
    }
    assert!(
        !format!(
            "{:?}",
            Holder {
                _inner: secret.clone()
            }
        )
        .contains("sk-live")
    );
}

/// Needs a real keychain (Secret Service, Keychain, Credential Manager), so it is
/// skipped in headless CI. Run it with `cargo test -- --ignored`.
#[test]
#[ignore = "needs an unlocked OS keychain"]
fn the_os_keychain_round_trips() {
    let store = KeyringSecretStore::with_service("nexus-core-test");
    let key = secret_key("test", &format!("acc_{}", std::process::id()));
    assert!(store.get(&key).unwrap().is_none());
    store
        .set(&key, &Secret::new("{\"access_token\":\"x\"}"))
        .unwrap();
    assert_eq!(
        store.get(&key).unwrap().unwrap().expose(),
        "{\"access_token\":\"x\"}"
    );
    store.delete(&key).unwrap();
    assert!(store.get(&key).unwrap().is_none());
    store.delete(&key).unwrap();
}
