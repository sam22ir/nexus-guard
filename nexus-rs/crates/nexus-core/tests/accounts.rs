//! Account model, the on-disk store, and resolution.

use nexus_core::accounts::{AccountStore, ResolveError, StoreError};
use nexus_core::catalog::Catalog;
use nexus_core::config_dir::ConfigPaths;
use nexus_core::policy::Mode;
use nexus_core::secrets::{MemorySecretStore, Secret, SecretError, SecretStore, secret_key};
use serde_json::json;
use tempfile::TempDir;

fn setup() -> (TempDir, ConfigPaths, Catalog) {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::new(dir.path().join("nexus-guard"));
    (dir, paths, Catalog::builtin())
}

fn store_with(paths: &ConfigPaths, catalog: &Catalog, accounts: &[(&str, &str)]) -> AccountStore {
    let mut store = AccountStore::open(paths).unwrap();
    for (service, label) in accounts {
        store.add(catalog, service, label).unwrap();
    }
    store
}

// ---- identity ---------------------------------------------------------------------

/// Node: NEW (plan: "`account_id` is a random stable id … renaming a label never
/// orphans a token").
#[test]
fn account_ids_are_random_and_not_derived_from_the_label() {
    let (_d, paths, catalog) = setup();
    let mut store = AccountStore::open(&paths).unwrap();
    let a = store.add(&catalog, "linear", "work").unwrap();
    let b = store.add(&catalog, "notion", "work").unwrap();
    assert_ne!(a.id, b.id, "same label, different accounts");
    assert!(a.id.starts_with("acc_") && a.id.len() == 4 + 32, "{}", a.id);
    assert!(a.id[4..].chars().all(|c| c.is_ascii_hexdigit()));
    assert!(!a.id.contains("work") && !a.id.contains("linear") && !a.id.contains(':'));
    // A second store on a fresh folder never reproduces an id.
    let (_d2, paths2, _) = setup();
    let again = AccountStore::open(&paths2)
        .unwrap()
        .add(&catalog, "linear", "work")
        .unwrap();
    assert_ne!(a.id, again.id);
}

/// Node: NEW (plan: keychain key `account:<service>:<account_id>`).
#[test]
fn renaming_a_label_keeps_the_id_and_so_the_keychain_key() {
    let (_d, paths, catalog) = setup();
    let mut store = AccountStore::open(&paths).unwrap();
    let id = store.add(&catalog, "linear", "work").unwrap().id;
    store.rename("linear", "work", "day job").unwrap();
    let reopened = AccountStore::open(&paths).unwrap();
    let account = reopened
        .accounts()
        .iter()
        .find(|a| a.label == "day job")
        .unwrap();
    assert_eq!(account.id, id);
    assert_eq!(
        secret_key("linear", &account.id),
        format!("account:linear:{id}")
    );
}

/// Node: NEW — a label with a colon is allowed and never changes the key.
#[test]
fn a_label_with_a_colon_never_changes_the_keychain_key() {
    let (_d, paths, catalog) = setup();
    let mut store = AccountStore::open(&paths).unwrap();
    let account = store.add(&catalog, "linear", "a:b:c").unwrap();
    let key = secret_key("linear", &account.id);
    assert_eq!(key.split(':').count(), 3, "{key}");
    assert!(!key.contains("a:b"));
}

// ---- labels -------------------------------------------------------------------------

/// Node: NEW (plan: "label, which is unique per service").
#[test]
fn labels_are_unique_per_service_ignoring_case_and_padding() {
    let (_d, paths, catalog) = setup();
    let mut store = AccountStore::open(&paths).unwrap();
    store.add(&catalog, "linear", "work").unwrap();
    assert!(matches!(
        store.add(&catalog, "linear", "work"),
        Err(StoreError::DuplicateLabel(_))
    ));
    assert!(matches!(
        store.add(&catalog, "linear", "  WORK "),
        Err(StoreError::DuplicateLabel(_))
    ));
    store.add(&catalog, "notion", "work").unwrap(); // another service may reuse it
    store.add(&catalog, "linear", "personal").unwrap();
    assert!(matches!(
        store.rename("linear", "personal", "Work"),
        Err(StoreError::DuplicateLabel(_))
    ));
    store.rename("linear", "work", "Work").unwrap(); // a case-only rename of itself is fine
}

#[test]
fn labels_are_trimmed_and_must_be_sensible() {
    let (_d, paths, catalog) = setup();
    let mut store = AccountStore::open(&paths).unwrap();
    assert_eq!(
        store.add(&catalog, "linear", "  work  ").unwrap().label,
        "work"
    );
    for bad in ["", "   ", "line\nbreak", "tab\there", &"x".repeat(65)] {
        assert!(
            matches!(
                store.add(&catalog, "linear", bad),
                Err(StoreError::InvalidLabel(_))
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn an_account_needs_a_service_nexus_knows() {
    let (_d, paths, catalog) = setup();
    let mut store = AccountStore::open(&paths).unwrap();
    assert!(matches!(
        store.add(&catalog, "nope", "x"),
        Err(StoreError::UnknownService(_))
    ));
    assert!(
        store.add(&catalog, "GitHub", "me").is_ok(),
        "service ids are matched ignoring case"
    );
    assert_eq!(store.accounts()[0].service, "github");
}

// ---- persistence ----------------------------------------------------------------------

/// Node: NEW (plan: "A store persisted as JSON in the user config folder, written
/// atomically with file mode 0600").
#[test]
fn the_store_round_trips_through_its_files() {
    let (_d, paths, catalog) = setup();
    let mut store = store_with(
        &paths,
        &catalog,
        &[("linear", "work"), ("linear", "personal")],
    );
    store
        .set_mode("linear", "personal", Mode::SafeWrites)
        .unwrap();
    let reopened = AccountStore::open(&paths).unwrap();
    assert_eq!(reopened.accounts().len(), 2);
    let by_label = |l: &str| {
        reopened
            .accounts()
            .iter()
            .find(|a| a.label == l)
            .unwrap()
            .clone()
    };
    assert_eq!(
        by_label("work").mode,
        Mode::ReadOnly,
        "read-only is the default"
    );
    assert_eq!(by_label("personal").mode, Mode::SafeWrites);
}

#[cfg(unix)]
#[test]
fn account_and_mode_files_are_private() {
    use std::os::unix::fs::PermissionsExt;
    let (_d, paths, catalog) = setup();
    let mut store = store_with(&paths, &catalog, &[("linear", "work")]);
    store.set_mode("linear", "work", Mode::SafeWrites).unwrap();
    for file in [paths.accounts(), paths.modes()] {
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o600,
            "{file:?}"
        );
    }
    assert_eq!(
        std::fs::metadata(paths.dir()).unwrap().permissions().mode() & 0o777,
        0o700
    );
}

#[test]
fn a_missing_store_is_empty() {
    let (_d, paths, _catalog) = setup();
    assert!(AccountStore::open(&paths).unwrap().accounts().is_empty());
}

/// Node: "edge: invalid JSON manifest is unresolved, no provider contact" (edge-cases)
/// — ADAPT: a damaged account list is an error, not an empty list, and is never
/// overwritten (that would orphan the keychain entries).
#[test]
fn a_damaged_account_file_is_an_error_and_is_left_alone() {
    let (_d, paths, _catalog) = setup();
    std::fs::create_dir_all(paths.dir()).unwrap();
    for text in [
        "{ nope",
        "[]",
        r#"{"version":99,"accounts":[]}"#,
        r#"{"version":1,"accounts":[{"id":"a"}]}"#,
    ] {
        std::fs::write(paths.accounts(), text).unwrap();
        assert!(
            matches!(AccountStore::open(&paths), Err(StoreError::Damaged(_))),
            "{text}"
        );
        assert_eq!(std::fs::read_to_string(paths.accounts()).unwrap(), text);
    }
}

#[test]
fn two_accounts_with_one_id_are_a_damaged_file() {
    let (_d, paths, _catalog) = setup();
    std::fs::create_dir_all(paths.dir()).unwrap();
    let dup = json!({ "version": 1, "accounts": [
        { "id": "acc_1", "service": "linear", "label": "a" },
        { "id": "acc_1", "service": "linear", "label": "b" },
    ]});
    std::fs::write(paths.accounts(), dup.to_string()).unwrap();
    assert!(matches!(
        AccountStore::open(&paths),
        Err(StoreError::Damaged(_))
    ));
}

// ---- modes ---------------------------------------------------------------------------

/// Node: "write grants: read from the app's own file, and anything unclear means no"
/// (remote-service) — ADAPT: keyed by account id; only the exact string counts.
#[test]
fn only_an_exact_safe_writes_entry_turns_writes_on() {
    let (_d, paths, catalog) = setup();
    let mut store = store_with(&paths, &catalog, &[("linear", "work")]);
    let id = store.accounts()[0].id.clone();
    let mode_after = |content: &str| {
        std::fs::write(paths.modes(), content).unwrap();
        AccountStore::open(&paths).unwrap().accounts()[0].mode
    };
    assert_eq!(
        mode_after(&json!({ "version": 1, "modes": { &id: "safe-writes" } }).to_string()),
        Mode::SafeWrites
    );
    for unclear in [
        "not json".to_string(),
        String::new(),
        "[]".to_string(),
        json!({ "version": 2, "modes": { &id: "safe-writes" } }).to_string(),
        json!({ "modes": { &id: "safe-writes" } }).to_string(),
        json!({ "version": 1, "modes": { &id: true } }).to_string(),
        json!({ "version": 1, "modes": { &id: "yes" } }).to_string(),
        json!({ "version": 1, "modes": { &id: "SAFE-WRITES" } }).to_string(),
        json!({ "version": 1, "modes": { &id: null } }).to_string(),
        json!({ "version": 1, "modes": { &id: "read-only" } }).to_string(),
        json!({ "version": 1, "modes": { "someone-else": "safe-writes" } }).to_string(),
        json!({ "version": 1, "modes": [id.clone()] }).to_string(),
    ] {
        assert_eq!(mode_after(&unclear), Mode::ReadOnly, "{unclear}");
    }
    std::fs::remove_file(paths.modes()).unwrap();
    assert_eq!(
        AccountStore::open(&paths).unwrap().accounts()[0].mode,
        Mode::ReadOnly,
        "missing file"
    );
    store.set_mode("linear", "work", Mode::SafeWrites).unwrap();
}

#[test]
fn one_bad_entry_does_not_switch_the_others_off_or_on() {
    let (_d, paths, catalog) = setup();
    let store = store_with(&paths, &catalog, &[("linear", "a"), ("linear", "b")]);
    let (a, b) = (
        store.accounts()[0].id.clone(),
        store.accounts()[1].id.clone(),
    );
    std::fs::write(
        paths.modes(),
        json!({ "version": 1, "modes": { &a: ["junk"], &b: "safe-writes" } }).to_string(),
    )
    .unwrap();
    let reopened = AccountStore::open(&paths).unwrap();
    assert_eq!(reopened.accounts()[0].mode, Mode::ReadOnly);
    assert_eq!(reopened.accounts()[1].mode, Mode::SafeWrites);
}

#[test]
fn switching_back_to_read_only_forgets_the_entry() {
    let (_d, paths, catalog) = setup();
    let mut store = store_with(&paths, &catalog, &[("linear", "work")]);
    store.set_mode("linear", "work", Mode::SafeWrites).unwrap();
    store.set_mode("linear", "work", Mode::ReadOnly).unwrap();
    let text = std::fs::read_to_string(paths.modes()).unwrap();
    assert!(!text.contains("safe-writes"), "{text}");
    assert!(matches!(
        store.set_mode("linear", "ghost", Mode::SafeWrites),
        Err(StoreError::NotFound(_))
    ));
}

// ---- removal --------------------------------------------------------------------------

struct FailingDelete;
impl SecretStore for FailingDelete {
    fn get(&self, _: &str) -> Result<Option<Secret>, SecretError> {
        Ok(None)
    }
    fn set(&self, _: &str, _: &Secret) -> Result<(), SecretError> {
        Ok(())
    }
    fn delete(&self, _: &str) -> Result<(), SecretError> {
        Err(SecretError::new("keychain locked"))
    }
}

/// Node: NEW (plan: "Removing an account … always deletes the keychain entry (today's
/// UI only filters state)").
#[test]
fn removing_an_account_deletes_its_keychain_entry_and_its_mode() {
    let (_d, paths, catalog) = setup();
    let mut store = store_with(
        &paths,
        &catalog,
        &[("linear", "work"), ("linear", "personal")],
    );
    store.set_mode("linear", "work", Mode::SafeWrites).unwrap();
    let secrets = MemorySecretStore::new();
    let work = store.accounts()[0].clone();
    let personal = store.accounts()[1].clone();
    secrets
        .set(&secret_key("linear", &work.id), &Secret::new("a"))
        .unwrap();
    secrets
        .set(&secret_key("linear", &personal.id), &Secret::new("b"))
        .unwrap();

    let removed = store.remove(&secrets, "linear", "Work").unwrap();
    assert_eq!(removed.id, work.id);
    assert!(
        secrets
            .get(&secret_key("linear", &work.id))
            .unwrap()
            .is_none()
    );
    assert!(
        secrets
            .get(&secret_key("linear", &personal.id))
            .unwrap()
            .is_some(),
        "the other account is untouched"
    );
    let reopened = AccountStore::open(&paths).unwrap();
    assert_eq!(reopened.accounts().len(), 1);
    assert!(
        !std::fs::read_to_string(paths.modes())
            .unwrap()
            .contains(&work.id)
    );
    assert!(matches!(
        store.remove(&secrets, "linear", "work"),
        Err(StoreError::NotFound(_))
    ));
}

#[test]
fn if_the_keychain_entry_cannot_be_deleted_the_account_stays() {
    let (_d, paths, catalog) = setup();
    let mut store = store_with(&paths, &catalog, &[("linear", "work")]);
    assert!(matches!(
        store.remove(&FailingDelete, "linear", "work"),
        Err(StoreError::Secret(_))
    ));
    assert_eq!(AccountStore::open(&paths).unwrap().accounts().len(), 1);
}

// ---- resolution --------------------------------------------------------------------------

fn resolve_reason(
    store: &AccountStore,
    catalog: &Catalog,
    service: &str,
    label: Option<&str>,
) -> ResolveError {
    store.resolve(catalog, service, label).unwrap_err()
}

#[test]
fn resolution_picks_exactly_one_account_or_says_why_not() {
    let (_d, paths, catalog) = setup();
    let store = store_with(
        &paths,
        &catalog,
        &[
            ("linear", "work"),
            ("linear", "personal"),
            ("notion", "main"),
        ],
    );

    // Named, in any case and with padding.
    assert_eq!(
        store
            .resolve(&catalog, "Linear", Some(" PERSONAL "))
            .unwrap()
            .label,
        "personal"
    );
    // Exactly one account: no name needed.
    assert_eq!(
        store.resolve(&catalog, "notion", None).unwrap().label,
        "main"
    );

    match resolve_reason(&store, &catalog, "linear", None) {
        ResolveError::Ambiguous { service, labels } => {
            assert_eq!(service, "linear");
            assert_eq!(
                labels,
                ["personal", "work"],
                "sorted, so the message is stable"
            );
        }
        other => panic!("{other:?}"),
    }
    assert!(matches!(
        resolve_reason(&store, &catalog, "linear", Some("other")),
        ResolveError::UnknownAccount { .. }
    ));
    // A bare service name never selects an account, even if there is only one.
    assert!(matches!(
        resolve_reason(&store, &catalog, "notion", Some("notion")),
        ResolveError::UnknownAccount { .. }
    ));
    assert!(matches!(
        resolve_reason(&store, &catalog, "linear", Some("linear")),
        ResolveError::UnknownAccount { .. }
    ));
    assert!(matches!(
        resolve_reason(&store, &catalog, "nope", None),
        ResolveError::UnknownService { .. }
    ));
    assert!(matches!(
        resolve_reason(&store, &catalog, "stripe", None),
        ResolveError::NoAccount { .. }
    ));
}

#[test]
fn every_resolution_failure_has_a_reason_an_agent_can_relay() {
    let (_d, paths, catalog) = setup();
    let store = store_with(
        &paths,
        &catalog,
        &[("linear", "work"), ("linear", "personal")],
    );
    let cases = [
        (
            resolve_reason(&store, &catalog, "nope", None),
            vec!["nope", "linear"],
        ),
        (
            resolve_reason(&store, &catalog, "linear", Some("x")),
            vec!["x", "work", "personal"],
        ),
        (
            resolve_reason(&store, &catalog, "linear", None),
            vec!["work", "personal", "name"],
        ),
        (
            resolve_reason(&store, &catalog, "stripe", None),
            vec!["stripe", "open Nexus", "add"],
        ),
    ];
    for (error, needles) in cases {
        let reason = error.reason();
        for needle in needles {
            assert!(
                reason.contains(needle),
                "{needle:?} missing from {reason:?}"
            );
        }
        for banned in ["token", "secret", "password"] {
            assert!(!reason.to_lowercase().contains(banned), "{reason}");
        }
    }
}
