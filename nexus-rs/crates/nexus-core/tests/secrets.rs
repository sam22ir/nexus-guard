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

// ---- redaction (M3: only the secret fields of the token JSON) ----------------------

const TOKEN_JSON: &str = r#"{"access_token":"at-live-0123456789","refresh_token":"rt-live-9876543210","expires_at":1760000000,"token_endpoint":"https://auth.example.com/oauth/token","client_id":"client-abc-12345678","client_secret":"cs-live-abcdef1234","auth_method":"post","resource":"https://mcp.example.com/mcp","scope":"read offline_access"}"#;

/// Node: NEW (plan: "redact only `access_token` and `refresh_token`").
#[test]
fn redact_masks_the_secret_fields_of_the_token_json() {
    let secret = Secret::new(TOKEN_JSON);
    let text = "echo at-live-0123456789 and rt-live-9876543210 and cs-live-abcdef1234 done";
    let clean = secret.redact(text);
    assert_eq!(
        clean,
        "echo [redacted] and [redacted] and [redacted] done"
    );
}

/// Node: NEW. The old rule masked every string of 8 or more characters, so a service's
/// result that mentioned the scope, a client id or the resource showed `[redacted]`.
#[test]
fn redact_leaves_the_fields_that_are_not_secret() {
    let secret = Secret::new(TOKEN_JSON);
    let text = "scope read offline_access, client client-abc-12345678, resource https://mcp.example.com/mcp, token endpoint https://auth.example.com/oauth/token, auth_method post";
    assert_eq!(secret.redact(text), text);
}

#[test]
fn redact_masks_the_whole_stored_value_and_a_bare_token() {
    let secret = Secret::new(TOKEN_JSON);
    assert_eq!(secret.redact(&format!("raw: {TOKEN_JSON}")), "raw: [redacted]");
    let bare = Secret::new("ghp_bareTokenValue1234");
    assert_eq!(
        bare.redact("x ghp_bareTokenValue1234 y"),
        "x [redacted] y"
    );
    // A bare value that is not a JSON object has no fields to pick out.
    let array = Secret::new(r#"["at-live-0123456789"]"#);
    assert_eq!(array.redact("keep at-live-0123456789"), "keep at-live-0123456789");
}

#[test]
fn redact_skips_secret_fields_too_short_to_mask_safely_and_missing_ones() {
    let short = Secret::new(r#"{"access_token":"abc","scope":"read"}"#);
    assert_eq!(short.redact("abc read"), "abc read");
    let none = Secret::new(r#"{"scope":"read-only-scope"}"#);
    assert_eq!(none.redact("read-only-scope"), "read-only-scope");
    let empty = Secret::new(r#"{"access_token":""}"#);
    assert_eq!(empty.redact("anything"), "anything");
}

/// Node: NEW. Constant-time compare is one shared function.
#[test]
fn constant_time_eq_compares_whole_values() {
    use nexus_core::secrets::constant_time_eq;
    assert!(constant_time_eq(b"state-123", b"state-123"));
    assert!(!constant_time_eq(b"state-123", b"state-124"));
    assert!(!constant_time_eq(b"state-123", b"state-1234"));
    assert!(!constant_time_eq(b"", b"x"));
    assert!(constant_time_eq(b"", b""));
}
