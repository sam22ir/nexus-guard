//! Secret storage: key format, the in-memory fake, redaction, and the OS keychain.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use nexus_core::secrets::{
    ChunkedSecretStore, ENTRY_LIMIT_UNITS, KeyringSecretStore, MemorySecretStore, Secret,
    SecretError, SecretStore, secret_key,
};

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

/// A realistic token record: JWT-like access and refresh tokens as JSON, `size` characters
/// in all (at least). The text varies along its length so a chunk put back in the wrong
/// order or twice is noticed.
fn token_record(size: usize) -> String {
    let mut state: u64 = 0x2545_F491_4F6C_DD1D;
    let mut word = |len: usize| -> String {
        const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
        (0..len)
            .map(|_| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                ALPHABET[(state >> 58) as usize] as char
            })
            .collect()
    };
    let each = size.saturating_sub(120) / 2;
    format!(
        "{{\"access_token\":\"{}\",\"refresh_token\":\"{}\",\"scope\":\"read\"}}",
        word(each),
        word(each)
    )
}

/// Needs a real keychain (Secret Service, Keychain, Credential Manager), so it is
/// skipped in headless CI. Run it with `cargo test -- --ignored`. The 2 KB and 4 KB
/// records are the ones the Windows Credential Manager would refuse as one entry.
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
    for size in [2048, 4096] {
        let record = token_record(size);
        store.set(&key, &Secret::new(record.clone())).unwrap();
        assert_eq!(store.get(&key).unwrap().unwrap().expose(), record, "{size}");
    }
    store
        .set(&key, &Secret::new("{\"access_token\":\"y\"}"))
        .unwrap();
    assert_eq!(
        store.get(&key).unwrap().unwrap().expose(),
        "{\"access_token\":\"y\"}"
    );
    store.delete(&key).unwrap();
    assert!(store.get(&key).unwrap().is_none());
    store.delete(&key).unwrap();
}

// ---- records too big for one keychain entry ----------------------------------------

/// What `windows-native-keyring-store` does: one entry per name, and a value over 1280
/// UTF-16 characters (2560 bytes) is refused. It can also be told to fail the Nth write
/// or the Nth delete from now, and to hold bigger values (an older, unlimited store).
#[derive(Clone)]
struct StrictEntries {
    shared: Arc<Mutex<Strict>>,
}

struct Strict {
    entries: BTreeMap<String, String>,
    limit: usize,
    writes: usize,
    deletes: usize,
    fail_write: Option<usize>,
    fail_delete: Option<usize>,
    /// An entry that cannot be read (the way a damaged or non-text one cannot).
    fail_get: Option<String>,
    /// Runs once, just before the next read of this entry (a concurrent writer, say).
    before_get: Option<(String, Box<dyn FnOnce() + Send>)>,
    /// The name of every read, in order.
    reads: Vec<String>,
}

impl StrictEntries {
    fn new() -> Self {
        StrictEntries {
            shared: Arc::new(Mutex::new(Strict {
                entries: BTreeMap::new(),
                limit: 1280,
                writes: 0,
                deletes: 0,
                fail_write: None,
                fail_delete: None,
                fail_get: None,
                before_get: None,
                reads: Vec::new(),
            })),
        }
    }

    fn without_limit() -> Self {
        let store = Self::new();
        store.shared.lock().unwrap().limit = usize::MAX;
        store
    }

    /// Fail the `n`th `set` from now (1 is the next one); nothing is written by it.
    fn fail_write(&self, n: usize) {
        let mut s = self.shared.lock().unwrap();
        s.writes = 0;
        s.fail_write = Some(n);
    }

    fn fail_delete(&self, n: usize) {
        let mut s = self.shared.lock().unwrap();
        s.deletes = 0;
        s.fail_delete = Some(n);
    }

    /// Reading this entry fails (writing and deleting it still work) until `heal`.
    fn fail_get(&self, name: &str) {
        self.shared.lock().unwrap().fail_get = Some(name.to_string());
    }

    /// Run `action` once, just before the next read of `name`.
    fn before_next_get(&self, name: &str, action: impl FnOnce() + Send + 'static) {
        self.shared.lock().unwrap().before_get = Some((name.to_string(), Box::new(action)));
    }

    fn reads_of(&self, name: &str) -> usize {
        let s = self.shared.lock().unwrap();
        s.reads.iter().filter(|n| n.as_str() == name).count()
    }

    fn heal(&self) {
        let mut s = self.shared.lock().unwrap();
        s.fail_write = None;
        s.fail_delete = None;
        s.fail_get = None;
    }

    fn writes_so_far(&self) -> usize {
        self.shared.lock().unwrap().writes
    }

    fn names(&self) -> Vec<String> {
        self.shared
            .lock()
            .unwrap()
            .entries
            .keys()
            .cloned()
            .collect()
    }

    fn raw(&self, name: &str) -> Option<String> {
        self.shared.lock().unwrap().entries.get(name).cloned()
    }

    fn put_raw(&self, name: &str, value: &str) {
        self.shared
            .lock()
            .unwrap()
            .entries
            .insert(name.to_string(), value.to_string());
    }

    fn remove_raw(&self, name: &str) {
        self.shared.lock().unwrap().entries.remove(name);
    }

    fn longest_entry_units(&self) -> usize {
        self.shared
            .lock()
            .unwrap()
            .entries
            .values()
            .map(|v| v.encode_utf16().count())
            .max()
            .unwrap_or(0)
    }
}

impl SecretStore for StrictEntries {
    fn get(&self, key: &str) -> Result<Option<Secret>, SecretError> {
        let before = {
            let mut s = self.shared.lock().unwrap();
            s.reads.push(key.to_string());
            match s.before_get.take() {
                Some((name, action)) if name == key => Some(action),
                other => {
                    s.before_get = other;
                    None
                }
            }
        };
        // Outside the lock: the action may use this store.
        if let Some(action) = before {
            action();
        }
        if self.shared.lock().unwrap().fail_get.as_deref() == Some(key) {
            return Err(SecretError::new(
                "The saved sign-in could not be read. Sign in to this account again.",
            ));
        }
        Ok(self.raw(key).map(Secret::new))
    }

    fn set(&self, key: &str, value: &Secret) -> Result<(), SecretError> {
        let mut s = self.shared.lock().unwrap();
        s.writes += 1;
        if s.fail_write == Some(s.writes) {
            return Err(SecretError::new("The system keychain refused the request."));
        }
        if value.expose().encode_utf16().count() > s.limit {
            return Err(SecretError::new("The system keychain refused the request."));
        }
        s.entries
            .insert(key.to_string(), value.expose().to_string());
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        let mut s = self.shared.lock().unwrap();
        s.deletes += 1;
        if s.fail_delete == Some(s.deletes) {
            return Err(SecretError::new("The system keychain refused the request."));
        }
        s.entries.remove(key);
        Ok(())
    }
}

const KEY: &str = "account:acme:acc_0123";

/// How many chunks a record is cut into: 1000 UTF-16 units each.
fn entries_for(record: &str) -> usize {
    record.encode_utf16().count().div_ceil(1000)
}

fn chunked() -> (StrictEntries, ChunkedSecretStore<StrictEntries>) {
    let raw = StrictEntries::new();
    (raw.clone(), ChunkedSecretStore::new(raw))
}

fn read(store: &impl SecretStore) -> Option<String> {
    store.get(KEY).unwrap().map(|s| s.expose().to_string())
}

#[test]
fn the_strict_fake_refuses_what_windows_refuses() {
    let raw = StrictEntries::new();
    let at_limit = "x".repeat(ENTRY_LIMIT_UNITS);
    raw.set("a", &Secret::new(at_limit)).unwrap();
    assert!(raw.set("b", &Secret::new("x".repeat(1281))).is_err());
    // An emoji is two UTF-16 units: 641 of them are 1282.
    assert!(raw.set("c", &Secret::new("😀".repeat(641))).is_err());
    assert_eq!(ENTRY_LIMIT_UNITS, 1280);
}

#[test]
fn a_4_kb_record_round_trips_as_chunks_each_under_the_limit() {
    let (raw, store) = chunked();
    let record = token_record(4096);
    assert!(record.len() >= 4000);
    store.set(KEY, &Secret::new(record.clone())).unwrap();
    assert_eq!(read(&store).unwrap(), record);
    let names = raw.names();
    assert!(names.contains(&KEY.to_string()));
    assert!(
        names.len() >= 5,
        "the header and at least four chunks: {names:?}"
    );
    assert!(raw.longest_entry_units() <= 1000);
    // The header holds no part of the record.
    assert!(raw.raw(KEY).unwrap().starts_with("nexus-chunked-v1:"));
    assert!(!record.contains(&raw.raw(KEY).unwrap()));
}

#[test]
fn a_2_kb_record_round_trips() {
    let (raw, store) = chunked();
    let record = token_record(2048);
    store.set(KEY, &Secret::new(record.clone())).unwrap();
    assert_eq!(read(&store).unwrap(), record);
    assert_eq!(
        raw.names().len(),
        1 + entries_for(&record),
        "{:?}",
        raw.names()
    );
    assert!(raw.names().len() >= 3);
}

#[test]
fn chunks_are_cut_between_characters_and_counted_in_utf16_units() {
    let (raw, store) = chunked();
    // Characters of 1, 2 (UTF-8: 2 and 3 bytes) and 2 (a surrogate pair) UTF-16 units.
    let record: String = "aé€😀".repeat(900);
    assert!(record.encode_utf16().count() > 3000);
    store.set(KEY, &Secret::new(record.clone())).unwrap();
    assert_eq!(read(&store).unwrap(), record);
    assert!(raw.longest_entry_units() <= 1000);
}

#[test]
fn a_record_that_fits_is_stored_exactly_as_before() {
    let (raw, store) = chunked();
    for record in [
        "{\"access_token\":\"x\"}".to_string(),
        "k".repeat(ENTRY_LIMIT_UNITS),
    ] {
        store.set(KEY, &Secret::new(record.clone())).unwrap();
        assert_eq!(raw.names(), vec![KEY.to_string()]);
        assert_eq!(raw.raw(KEY).unwrap(), record);
        assert_eq!(read(&store).unwrap(), record);
    }
    assert_eq!(
        store.get("nothing").unwrap().map(|s| s.expose().len()),
        None
    );
}

#[test]
fn a_record_saved_before_chunking_still_reads() {
    // Old records are one entry, of any size the store took then.
    let raw = StrictEntries::without_limit();
    let store = ChunkedSecretStore::new(raw.clone());
    for record in [
        token_record(300),
        token_record(2048),
        "plain-api-key".to_string(),
    ] {
        raw.put_raw(KEY, &record);
        assert_eq!(read(&store).unwrap(), record);
    }
    // And it is replaced and deleted like any other.
    store
        .set(KEY, &Secret::new("{\"access_token\":\"new\"}"))
        .unwrap();
    assert_eq!(raw.names(), vec![KEY.to_string()]);
    store.delete(KEY).unwrap();
    assert!(raw.names().is_empty());
}

#[test]
fn a_value_that_looks_like_a_header_is_stored_chunked_and_comes_back() {
    let (raw, store) = chunked();
    let record = "nexus-chunked-v1:a:1:5";
    store.set(KEY, &Secret::new(record)).unwrap();
    assert_eq!(read(&store).unwrap(), record);
    assert!(raw.names().len() > 1);
}

#[test]
fn a_record_that_shrinks_leaves_no_old_chunks() {
    let (raw, store) = chunked();
    store.set(KEY, &Secret::new(token_record(4096))).unwrap();
    let long_names = raw.names();
    let two_kb = token_record(2048);
    store.set(KEY, &Secret::new(two_kb.clone())).unwrap();
    assert_eq!(read(&store).unwrap(), two_kb);
    assert_eq!(
        raw.names().len(),
        1 + entries_for(&two_kb),
        "{:?}",
        raw.names()
    );
    assert!(raw.names().len() < long_names.len());
    // Down to one entry: the header is replaced by the value itself.
    let small = "{\"access_token\":\"small\"}";
    store.set(KEY, &Secret::new(small)).unwrap();
    assert_eq!(read(&store).unwrap(), small);
    assert_eq!(raw.names(), vec![KEY.to_string()]);
    // And back up: the chunks are made again.
    let four_kb = token_record(4096);
    store.set(KEY, &Secret::new(four_kb.clone())).unwrap();
    assert_eq!(read(&store).unwrap(), four_kb);
}

#[test]
fn a_record_that_grows_or_is_rewritten_leaves_nothing_behind() {
    let (raw, store) = chunked();
    let mut expected = 0;
    for size in [2048, 4096, 3000, 4096, 2048, 5000] {
        let record = token_record(size);
        store.set(KEY, &Secret::new(record.clone())).unwrap();
        assert_eq!(read(&store).unwrap(), record, "{size}");
        // Exactly the header and the chunks of this record.
        let chunks = raw.names().len() - 1;
        assert_eq!(chunks, entries_for(&record), "{size}");
        expected += 1;
    }
    assert_eq!(expected, 6);
}

/// A write that fails part way: the old record is still the one that reads (it is not
/// replaced by a mix of old and new), whatever write fails and whatever was stored before.
#[test]
fn a_half_written_set_leaves_the_old_value_readable() {
    let old_records: [Option<String>; 4] = [
        None,
        Some("{\"access_token\":\"old-plain\"}".to_string()),
        Some(token_record(2048)),
        Some(token_record(4096)),
    ];
    for old in &old_records {
        for new in [token_record(2048), token_record(4096), token_record(5000)] {
            // How many writes a clean set of `new` makes over `old`.
            let (probe_raw, probe) = chunked();
            if let Some(old) = old {
                probe.set(KEY, &Secret::new(old.clone())).unwrap();
            }
            let before = probe_raw.writes_so_far();
            probe.set(KEY, &Secret::new(new.clone())).unwrap();
            let writes = probe_raw.writes_so_far() - before;
            assert!(writes >= 3, "{writes}");

            for n in 1..=writes {
                let (raw, store) = chunked();
                if let Some(old) = old {
                    store.set(KEY, &Secret::new(old.clone())).unwrap();
                }
                raw.fail_write(n);
                let outcome = store.set(KEY, &Secret::new(new.clone()));
                assert!(outcome.is_err(), "write {n} of {writes} was meant to fail");
                raw.heal();
                assert_eq!(
                    read(&store),
                    old.clone(),
                    "after a failure at write {n} of {writes}"
                );
                // A later good set works and leaves exactly one record.
                store.set(KEY, &Secret::new(new.clone())).unwrap();
                assert_eq!(read(&store).unwrap(), new);
                assert_eq!(raw.names().len() - 1, entries_for(&new));
                store.delete(KEY).unwrap();
                assert!(raw.names().is_empty(), "{:?}", raw.names());
            }
        }
    }
}

#[test]
fn a_half_written_set_to_a_small_record_keeps_the_old_chunked_one() {
    let (raw, store) = chunked();
    let old = token_record(4096);
    store.set(KEY, &Secret::new(old.clone())).unwrap();
    raw.fail_write(1);
    assert!(
        store
            .set(KEY, &Secret::new("{\"access_token\":\"s\"}"))
            .is_err()
    );
    raw.heal();
    assert_eq!(read(&store).unwrap(), old);
}

#[test]
fn a_failure_while_removing_old_chunks_is_reported_and_the_new_record_stands() {
    let (raw, store) = chunked();
    store.set(KEY, &Secret::new(token_record(4096))).unwrap();
    let new = token_record(2048);
    raw.fail_delete(1);
    assert!(store.set(KEY, &Secret::new(new.clone())).is_err());
    raw.heal();
    assert_eq!(read(&store).unwrap(), new);
    // The next set (or a delete) clears what was left.
    store.set(KEY, &Secret::new(new.clone())).unwrap();
    assert_eq!(
        raw.names().len(),
        1 + entries_for(&new),
        "{:?}",
        raw.names()
    );
    store.delete(KEY).unwrap();
    assert!(raw.names().is_empty());
}

#[test]
fn a_missing_chunk_is_an_error_not_part_of_a_secret() {
    let (raw, store) = chunked();
    let record = token_record(4096);
    store.set(KEY, &Secret::new(record.clone())).unwrap();
    let chunk_names: Vec<String> = raw
        .names()
        .into_iter()
        .filter(|n| n.starts_with(&format!("{KEY}#")))
        .collect();
    assert!(chunk_names.len() >= 4);
    for name in &chunk_names {
        let kept = raw.raw(name).unwrap();
        raw.remove_raw(name);
        let outcome = store.get(KEY);
        assert!(
            outcome.is_err(),
            "missing {name} must fail, not give {outcome:?}"
        );
        raw.put_raw(name, &kept);
        assert_eq!(read(&store).unwrap(), record);
    }
}

#[test]
fn a_chunk_that_changed_length_or_a_damaged_header_is_an_error() {
    let (raw, store) = chunked();
    let record = token_record(4096);
    store.set(KEY, &Secret::new(record.clone())).unwrap();
    let header = raw.raw(KEY).unwrap();
    let first_chunk = raw
        .names()
        .into_iter()
        .find(|n| n.starts_with(&format!("{KEY}#")))
        .unwrap();
    let chunk = raw.raw(&first_chunk).unwrap();

    // One character short, one too long.
    raw.put_raw(&first_chunk, &chunk[1..]);
    assert!(store.get(KEY).is_err());
    raw.put_raw(&first_chunk, &format!("{chunk}x"));
    assert!(store.get(KEY).is_err());
    raw.put_raw(&first_chunk, &chunk);
    assert_eq!(read(&store).unwrap(), record);

    // A header that says a different length, or a different number of chunks, or garbage.
    let parts: Vec<&str> = header.split(':').collect();
    for bad in [
        format!(
            "{}:{}:{}:{}",
            parts[0],
            parts[1],
            parts[2],
            record.len() + 1
        ),
        format!("{}:{}:{}:{}", parts[0], parts[1], "2", parts[3]),
        format!("{}:{}:{}:{}", parts[0], parts[1], "99", parts[3]),
        format!("{}:{}:{}:{}", parts[0], "c", parts[2], parts[3]),
        format!("{}:{}:{}", parts[0], parts[1], parts[2]),
        format!("{header}:extra"),
        "nexus-chunked-v1:".to_string(),
    ] {
        raw.put_raw(KEY, &bad);
        assert!(store.get(KEY).is_err(), "{bad}");
    }
}

#[test]
fn delete_removes_the_header_and_every_chunk() {
    let (raw, store) = chunked();
    store.delete(KEY).unwrap(); // nothing there is fine
    for size in [300, 2048, 4096] {
        store.set(KEY, &Secret::new(token_record(size))).unwrap();
        store
            .set(KEY, &Secret::new(token_record(size + 900)))
            .unwrap();
        store.delete(KEY).unwrap();
        assert!(raw.names().is_empty(), "{size}: {:?}", raw.names());
        assert!(store.get(KEY).unwrap().is_none());
    }
    // Chunks left by a write that failed before its header are removed too.
    store.set(KEY, &Secret::new(token_record(300))).unwrap();
    raw.fail_write(3);
    assert!(store.set(KEY, &Secret::new(token_record(4096))).is_err());
    raw.heal();
    assert!(raw.names().len() > 1);
    store.delete(KEY).unwrap();
    assert!(raw.names().is_empty(), "{:?}", raw.names());
    // Other keys are not touched.
    store
        .set("other", &Secret::new(token_record(2048)))
        .unwrap();
    store.set(KEY, &Secret::new(token_record(2048))).unwrap();
    store.delete(KEY).unwrap();
    assert!(raw.names().iter().all(|n| n.starts_with("other")));
    assert_eq!(
        store.get("other").unwrap().unwrap().expose(),
        token_record(2048)
    );
}

/// An entry that cannot be read must still be replaceable: "sign in to this account again"
/// writes a new record, and that write must not fail on the same unreadable entry.
#[test]
fn an_unreadable_entry_can_still_be_replaced_and_read_back() {
    for old in [
        token_record(300),
        token_record(2048),
        token_record(4096),
        "nexus-chunked-v1:b:3:2500".to_string(),
    ] {
        for new in [token_record(300), token_record(2048), token_record(4096)] {
            let (raw, store) = chunked();
            if old.starts_with("nexus-chunked") {
                raw.put_raw(KEY, &old);
                raw.put_raw(&format!("{KEY}#b1"), "stale");
            } else {
                store.set(KEY, &Secret::new(old.clone())).unwrap();
            }
            raw.fail_get(KEY);
            assert!(store.get(KEY).is_err());
            store.set(KEY, &Secret::new(new.clone())).unwrap();
            raw.heal();
            assert_eq!(read(&store).unwrap(), new);
            let expected = if new.encode_utf16().count() <= ENTRY_LIMIT_UNITS {
                1
            } else {
                1 + entries_for(&new)
            };
            assert_eq!(raw.names().len(), expected, "{:?}", raw.names());
        }
    }
}

/// Review N1: a chunked write over a plain record that fails part way leaves chunks behind.
/// A later plain set must clear them, whatever was stored before it.
#[test]
fn a_plain_set_clears_chunks_left_by_a_failed_chunked_write() {
    let (raw, store) = chunked();
    let plain = "{\"access_token\":\"plain\"}";
    store.set(KEY, &Secret::new(plain)).unwrap();
    // The chunked write lands its first chunk and fails on the second.
    raw.fail_write(2);
    assert!(store.set(KEY, &Secret::new(token_record(4096))).is_err());
    raw.heal();
    assert_eq!(read(&store).unwrap(), plain, "the plain record still reads");
    assert!(
        raw.names()
            .iter()
            .any(|n| n.starts_with(&format!("{KEY}#"))),
        "the failed write left a chunk behind: {:?}",
        raw.names()
    );
    store
        .set(KEY, &Secret::new("{\"access_token\":\"plain2\"}"))
        .unwrap();
    assert_eq!(raw.names(), vec![KEY.to_string()], "nothing is left over");
}

/// Review N2: a reader that runs while a `set` switches sets finds a chunk gone. That is not
/// a damaged record: the read starts over from the header and gets the new record.
#[test]
fn a_read_that_meets_a_concurrent_set_reads_again_and_gets_the_new_record() {
    let (raw, store) = chunked();
    let old = token_record(4096);
    let new = format!("{}-newer", token_record(4096));
    store.set(KEY, &Secret::new(old)).unwrap();
    let writer = ChunkedSecretStore::new(raw.clone());
    let record = new.clone();
    // After the reader has the header (set A) and before it reads the first chunk, a writer
    // switches the header to set B and removes set A.
    raw.before_next_get(&format!("{KEY}#a1"), move || {
        writer.set(KEY, &Secret::new(record)).unwrap();
    });
    let before = raw.reads_of(KEY);
    assert_eq!(read(&store).unwrap(), new);
    // The reader read the header twice and the writer's own `set` read it once.
    assert_eq!(raw.reads_of(KEY) - before, 3, "the header was read again");
}

/// A record that is still torn on the second attempt is an error, after exactly one retry.
#[test]
fn a_record_still_torn_on_the_second_read_is_an_error_after_one_retry() {
    let (raw, store) = chunked();
    store.set(KEY, &Secret::new(token_record(4096))).unwrap();
    raw.remove_raw(&format!("{KEY}#a2"));
    let before = raw.reads_of(KEY);
    assert!(store.get(KEY).is_err());
    assert_eq!(raw.reads_of(KEY) - before, 2, "one retry, no more");
    // A damaged header is not a race: no retry.
    raw.put_raw(KEY, "nexus-chunked-v1:zzz");
    let before = raw.reads_of(KEY);
    assert!(store.get(KEY).is_err());
    assert_eq!(raw.reads_of(KEY) - before, 1);
}

#[test]
fn a_record_too_big_for_any_number_of_chunks_is_refused_and_writes_nothing() {
    let (raw, store) = chunked();
    let outcome = store.set(KEY, &Secret::new("z".repeat(70_000)));
    assert!(outcome.is_err());
    assert!(raw.names().is_empty());
}

#[test]
fn no_error_text_holds_a_secret_or_a_chunk() {
    let (raw, store) = chunked();
    let marker = "SECRETMARKER";
    let record = format!("{marker}{}", token_record(4096));
    let mut texts = Vec::new();

    store.set(KEY, &Secret::new(record.clone())).unwrap();
    // Every way a read can fail.
    let chunk_name = raw
        .names()
        .into_iter()
        .find(|n| n.starts_with(&format!("{KEY}#")))
        .unwrap();
    let chunk = raw.raw(&chunk_name).unwrap();
    raw.remove_raw(&chunk_name);
    texts.push(store.get(KEY).unwrap_err().to_string());
    raw.put_raw(&chunk_name, &chunk[1..]);
    texts.push(store.get(KEY).unwrap_err().to_string());
    raw.put_raw(&chunk_name, &chunk);
    raw.put_raw(KEY, "nexus-chunked-v1:zzz");
    texts.push(store.get(KEY).unwrap_err().to_string());
    // Failed writes and deletes.
    raw.put_raw(KEY, &raw.raw(KEY).unwrap());
    for n in 1..=3 {
        raw.fail_write(n);
        if let Err(e) = store.set(KEY, &Secret::new(record.clone())) {
            texts.push(e.to_string());
        }
    }
    raw.heal();
    raw.fail_delete(1);
    if let Err(e) = store.delete(KEY) {
        texts.push(e.to_string());
    }
    raw.heal();
    texts.push(
        store
            .set(KEY, &Secret::new("z".repeat(70_000)))
            .unwrap_err()
            .to_string(),
    );
    texts.push(format!("{store:?}"));
    texts.push(format!(
        "{:?}",
        KeyringSecretStore::with_service("nexus-core-test")
    ));

    assert!(texts.len() >= 6);
    for text in &texts {
        assert!(!text.contains(marker), "{text}");
        assert!(!text.contains("access_token"), "{text}");
        assert!(!text.contains(&chunk[..20]), "{text}");
        assert!(text.len() < 200, "{text}");
    }
}

// ---- redaction (M3: only the secret fields of the token JSON) ----------------------

const TOKEN_JSON: &str = r#"{"access_token":"at-live-0123456789","refresh_token":"rt-live-9876543210","expires_at":1760000000,"token_endpoint":"https://auth.example.com/oauth/token","client_id":"client-abc-12345678","client_secret":"cs-live-abcdef1234","auth_method":"post","resource":"https://mcp.example.com/mcp","scope":"read offline_access"}"#;

/// Node: NEW (plan: "redact only `access_token` and `refresh_token`").
#[test]
fn redact_masks_the_secret_fields_of_the_token_json() {
    let secret = Secret::new(TOKEN_JSON);
    let text = "echo at-live-0123456789 and rt-live-9876543210 and cs-live-abcdef1234 done";
    let clean = secret.redact(text);
    assert_eq!(clean, "echo [redacted] and [redacted] and [redacted] done");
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
    assert_eq!(
        secret.redact(&format!("raw: {TOKEN_JSON}")),
        "raw: [redacted]"
    );
    let bare = Secret::new("ghp_bareTokenValue1234");
    assert_eq!(bare.redact("x ghp_bareTokenValue1234 y"), "x [redacted] y");
    // A bare value that is not a JSON object has no fields to pick out.
    let array = Secret::new(r#"["at-live-0123456789"]"#);
    assert_eq!(
        array.redact("keep at-live-0123456789"),
        "keep at-live-0123456789"
    );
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
