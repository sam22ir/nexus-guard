//! Credentials live in the OS keychain, never in a Nexus file.
//!
//! Key format: `account:<service>:<account_id>`; the value is the token JSON. The id is
//! random and stable, so renaming an account's label never orphans its entry.
//!
//! Nothing here derives `Debug` on a type that holds a secret, and [`Secret`] prints as
//! `Secret([redacted])`, so a stray `{:?}` in a log line cannot leak a token.
//!
//! One keychain entry holds at most 1280 UTF-16 characters on Windows (the Credential
//! Manager's 2560 bytes), and a real token record (JWT access and refresh tokens as JSON)
//! is about 1500. [`ChunkedSecretStore`] therefore stores a record that does not fit as
//! several entries; see its docs for the format. [`KeyringSecretStore`] uses it on every
//! system, so the format is the same everywhere.

use std::collections::HashMap;
use std::fmt;
use std::sync::{Arc, Mutex};

/// The service name entries are filed under in the OS keychain. It is the one today's
/// app uses, so the macOS access list keeps pointing at the same name.
pub const KEYRING_SERVICE: &str = "com.nexusguard.app";

/// The keychain key for one account's credential.
pub fn secret_key(service: &str, account_id: &str) -> String {
    format!("account:{service}:{account_id}")
}

/// A credential. Read it with [`Secret::expose`] at the one place that needs it.
#[derive(Clone)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: impl Into<String>) -> Self {
        Secret(value.into())
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    /// `text` with this secret removed: the whole value and, when the value is the stored
    /// token JSON, the strings in its secret fields ([`SECRET_FIELDS`]). Other fields (the
    /// scope, a client id, a resource URL, the token endpoint) are not secret and stay.
    pub fn redact(&self, text: &str) -> String {
        let mut needles = vec![self.0.clone()];
        if let Ok(serde_json::Value::Object(map)) =
            serde_json::from_str::<serde_json::Value>(&self.0)
        {
            needles.extend(
                SECRET_FIELDS
                    .iter()
                    .filter_map(|field| map.get(*field))
                    .filter_map(|v| v.as_str())
                    .filter(|s| s.len() >= MIN_FIELD_LEN)
                    .map(str::to_string),
            );
        }
        needles.sort_by_key(|n| std::cmp::Reverse(n.len()));
        let mut out = text.to_string();
        for needle in needles.iter().filter(|n| !n.is_empty()) {
            out = out.replace(needle.as_str(), "[redacted]");
        }
        out
    }
}

/// The fields of the stored token JSON that are secret. `client_secret` is not in the
/// brief's list; it is a credential in the same record, so it is masked too.
pub const SECRET_FIELDS: &[&str] = &["access_token", "refresh_token", "client_secret"];

/// A secret field shorter than this is not masked (replacing a 3-letter string everywhere
/// would wreck the text). Real tokens are far longer. The whole stored value is always masked.
const MIN_FIELD_LEN: usize = 8;

/// Do `a` and `b` hold the same bytes? Takes the same time wherever they differ, so a
/// caller cannot learn a secret one byte at a time. The one compare Nexus uses for the
/// local access token, the OAuth `state` and anything else secret.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= usize::from(a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(0));
    }
    diff == 0
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret([redacted])")
    }
}

/// A failure to reach the keychain. The text never contains a secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SecretError {
    message: String,
}

impl SecretError {
    pub fn new(message: impl Into<String>) -> Self {
        SecretError {
            message: message.into(),
        }
    }
}

impl fmt::Display for SecretError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SecretError {}

pub trait SecretStore: Send + Sync {
    /// `Ok(None)` when there is no entry.
    fn get(&self, key: &str) -> Result<Option<Secret>, SecretError>;
    fn set(&self, key: &str, value: &Secret) -> Result<(), SecretError>;
    /// Deleting an entry that is not there is not an error.
    fn delete(&self, key: &str) -> Result<(), SecretError>;
}

/// An in-memory store for tests and fakes. Clones share their contents.
#[derive(Clone, Default)]
pub struct MemorySecretStore {
    entries: Arc<Mutex<HashMap<String, Secret>>>,
}

impl MemorySecretStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, HashMap<String, Secret>> {
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

impl fmt::Debug for MemorySecretStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "MemorySecretStore({} entries)", self.lock().len())
    }
}

impl SecretStore for MemorySecretStore {
    fn get(&self, key: &str) -> Result<Option<Secret>, SecretError> {
        Ok(self.lock().get(key).cloned())
    }

    fn set(&self, key: &str, value: &Secret) -> Result<(), SecretError> {
        self.lock().insert(key.to_string(), value.clone());
        Ok(())
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        self.lock().remove(key);
        Ok(())
    }
}

// ---- records too big for one keychain entry ------------------------------------------

/// The most one keychain entry can hold on every supported system, counted in UTF-16 code
/// units: the Windows Credential Manager refuses a password over 2560 bytes. A record up
/// to this size is stored as one entry, exactly as before chunking existed.
pub const ENTRY_LIMIT_UNITS: usize = 1280;

/// The size of one chunk: well under [`ENTRY_LIMIT_UNITS`].
const CHUNK_UNITS: usize = 1000;

/// The most chunks one record may use (64,000 characters, far above any token record).
const MAX_CHUNKS: usize = 64;

/// The start of a header entry. A value that starts with it is always stored as a chunked
/// record, so a plain value is never mistaken for a header.
const HEADER_PREFIX: &str = "nexus-chunked-v1:";

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// The text a reader gets when a chunked record cannot be put back together. Fixed; it
/// never repeats any part of the record.
fn unreadable() -> SecretError {
    SecretError::new("The saved sign-in could not be read. Sign in to this account again.")
}

/// A record is written to one of two sets of chunk entries, `key#a1`, `key#a2`, ... or
/// `key#b1`, ..., and the header entry names the set that is current. A new record goes to
/// the other set, so the old one stays whole until the header is switched.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Slot {
    A,
    B,
}

impl Slot {
    fn other(self) -> Slot {
        match self {
            Slot::A => Slot::B,
            Slot::B => Slot::A,
        }
    }

    fn tag(self) -> char {
        match self {
            Slot::A => 'a',
            Slot::B => 'b',
        }
    }
}

fn chunk_name(key: &str, slot: Slot, number: usize) -> String {
    format!("{key}#{}{number}", slot.tag())
}

/// The first entry of a chunked record: where the chunks are, how many, and the length of
/// the whole record, so a reader can refuse a record that is not all there.
struct Header {
    slot: Slot,
    chunks: usize,
    units: usize,
}

impl Header {
    fn encode(&self) -> String {
        format!(
            "{HEADER_PREFIX}{}:{}:{}",
            self.slot.tag(),
            self.chunks,
            self.units
        )
    }

    fn parse(raw: &str) -> Option<Header> {
        let mut parts = raw.strip_prefix(HEADER_PREFIX)?.split(':');
        let slot = match parts.next()? {
            "a" => Slot::A,
            "b" => Slot::B,
            _ => return None,
        };
        let chunks: usize = parts.next()?.parse().ok()?;
        let units: usize = parts.next()?.parse().ok()?;
        if parts.next().is_some()
            || !(1..=MAX_CHUNKS).contains(&chunks)
            || units == 0
            || units > MAX_CHUNKS * CHUNK_UNITS
        {
            return None;
        }
        Some(Header {
            slot,
            chunks,
            units,
        })
    }
}

/// `text` cut into pieces of at most [`CHUNK_UNITS`] UTF-16 units, only between characters.
fn split_chunks(text: &str) -> Vec<&str> {
    let mut pieces = Vec::new();
    let (mut start, mut used) = (0, 0);
    for (at, c) in text.char_indices() {
        let width = c.len_utf16();
        if used + width > CHUNK_UNITS {
            pieces.push(&text[start..at]);
            start = at;
            used = 0;
        }
        used += width;
    }
    pieces.push(&text[start..]);
    pieces
}

/// A [`SecretStore`] over a store of single, size-limited entries (`inner`) that saves a
/// record too big for one entry as several.
///
/// - A record of at most [`ENTRY_LIMIT_UNITS`] UTF-16 characters is one entry under `key`,
///   exactly as before, so every sign-in saved earlier still reads.
/// - A bigger record is cut into chunks of at most 1000 characters (never inside a
///   character) under `key#a1`, `key#a2`, ... (or `key#b1`, ...), and `key` holds a header
///   `nexus-chunked-v1:<set>:<chunks>:<length>`.
/// - `get` puts the chunks back together and fails (an error, never part of a secret) if
///   the header is damaged, a chunk is missing or the length does not match. A missing
///   chunk or wrong length is tried once more from the header first, because a `set` at
///   the same time looks the same for a moment.
/// - `set` writes the new chunks to the set the header does not use, then switches the
///   header, then removes the old chunks. A write that fails before the header switch
///   leaves the old record whole and readable; a failure while removing old chunks is
///   reported but the new record is already in place.
/// - `delete` removes every chunk of both sets and then the header, so nothing is left.
///
/// Two writers at once can still leave a mix whose length happens to match; `SECURITY.md`
/// lists that as accepted (the result is "sign in again").
pub struct ChunkedSecretStore<S> {
    inner: S,
}

/// One attempt to read a record.
enum Read {
    Done(Option<Secret>),
    /// A chunk was missing or the length was wrong: damaged, or a `set` was running.
    Torn,
}

impl<S: SecretStore> ChunkedSecretStore<S> {
    pub fn new(inner: S) -> Self {
        ChunkedSecretStore { inner }
    }

    fn read(&self, key: &str) -> Result<Read, SecretError> {
        let Some(first) = self.inner.get(key)? else {
            return Ok(Read::Done(None));
        };
        if !first.expose().starts_with(HEADER_PREFIX) {
            return Ok(Read::Done(Some(first)));
        }
        let header = Header::parse(first.expose()).ok_or_else(unreadable)?;
        let mut whole = String::with_capacity(header.units);
        for number in 1..=header.chunks {
            match self.inner.get(&chunk_name(key, header.slot, number))? {
                Some(chunk) => whole.push_str(chunk.expose()),
                None => return Ok(Read::Torn),
            }
        }
        if units(&whole) != header.units {
            return Ok(Read::Torn);
        }
        Ok(Read::Done(Some(Secret::new(whole))))
    }

    /// Delete the chunks of `slot` after the first `keep`. Chunks are written from the
    /// first and removed from the last, so the ones that exist are always a run from 1.
    fn remove_chunks(&self, key: &str, slot: Slot, keep: usize) -> Result<(), SecretError> {
        let mut present = 0;
        while present < MAX_CHUNKS
            && self
                .inner
                .get(&chunk_name(key, slot, present + 1))?
                .is_some()
        {
            present += 1;
        }
        for number in (keep + 1..=present).rev() {
            self.inner.delete(&chunk_name(key, slot, number))?;
        }
        Ok(())
    }
}

impl<S> fmt::Debug for ChunkedSecretStore<S> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ChunkedSecretStore")
    }
}

impl<S: SecretStore> SecretStore for ChunkedSecretStore<S> {
    fn get(&self, key: &str) -> Result<Option<Secret>, SecretError> {
        // A `set` that runs at the same time switches the header and then removes the old
        // chunks, so a reader can find a chunk gone (or a mix whose length is wrong) when
        // nothing is damaged. Read the header again and try the whole read once more; only
        // a second failure is an error.
        match self.read(key)? {
            Read::Done(record) => Ok(record),
            Read::Torn => match self.read(key)? {
                Read::Done(record) => Ok(record),
                Read::Torn => Err(unreadable()),
            },
        }
    }

    fn set(&self, key: &str, value: &Secret) -> Result<(), SecretError> {
        let text = value.expose();

        if units(text) <= ENTRY_LIMIT_UNITS && !text.starts_with(HEADER_PREFIX) {
            self.inner.set(key, value)?;
            // Always clear the chunks of both sets, whatever was here: a chunked write that
            // failed part way over a plain record leaves some behind, and nothing else
            // would ever remove them. It costs two reads that find nothing.
            self.remove_chunks(key, Slot::A, 0)?;
            return self.remove_chunks(key, Slot::B, 0);
        }

        // Which set the header uses now. An entry that cannot be read (damaged, or not
        // text) must still be replaceable, or "sign in again" would fail the same way every
        // time: its state is then unknown, so the new record goes to set A and every older
        // chunk is cleared after it.
        let old_header = self
            .inner
            .get(key)
            .ok()
            .flatten()
            .and_then(|old| Header::parse(old.expose()));
        let pieces = split_chunks(text);
        if pieces.len() > MAX_CHUNKS {
            return Err(SecretError::new(
                "The sign-in is too large for the system keychain.",
            ));
        }
        let slot = old_header.map_or(Slot::A, |h| h.slot.other());
        for (index, piece) in pieces.iter().enumerate() {
            self.inner
                .set(&chunk_name(key, slot, index + 1), &Secret::new(*piece))?;
        }
        let header = Header {
            slot,
            chunks: pieces.len(),
            units: units(text),
        };
        self.inner.set(key, &Secret::new(header.encode()))?;
        // The new record is in place. What is left of older ones (a longer record in this
        // set, the other set, chunks of an earlier failed write) goes now.
        self.remove_chunks(key, slot, pieces.len())?;
        self.remove_chunks(key, slot.other(), 0)
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        self.remove_chunks(key, Slot::A, 0)?;
        self.remove_chunks(key, Slot::B, 0)?;
        self.inner.delete(key)
    }
}

/// The OS keychain: Secret Service on Linux, Keychain on macOS, Credential Manager on
/// Windows. None of these gives per-app access control on Linux or Windows, so this
/// protects against other users and stolen disks, not a hostile process of the same user.
/// A record too big for one entry is stored as several (see [`ChunkedSecretStore`]).
pub struct KeyringSecretStore {
    service: String,
    chunked: ChunkedSecretStore<KeyringEntries>,
}

impl KeyringSecretStore {
    pub fn new() -> Self {
        Self::with_service(KEYRING_SERVICE)
    }

    pub fn with_service(service: impl Into<String>) -> Self {
        let service = service.into();
        KeyringSecretStore {
            chunked: ChunkedSecretStore::new(KeyringEntries {
                service: service.clone(),
            }),
            service,
        }
    }
}

impl Default for KeyringSecretStore {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for KeyringSecretStore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "KeyringSecretStore({})", self.service)
    }
}

impl SecretStore for KeyringSecretStore {
    fn get(&self, key: &str) -> Result<Option<Secret>, SecretError> {
        self.chunked.get(key)
    }

    fn set(&self, key: &str, value: &Secret) -> Result<(), SecretError> {
        self.chunked.set(key, value)
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        self.chunked.delete(key)
    }
}

/// One OS keychain entry per name, no chunking.
struct KeyringEntries {
    service: String,
}

impl KeyringEntries {
    fn entry(&self, key: &str) -> Result<keyring::Entry, SecretError> {
        keyring::Entry::new(&self.service, key).map_err(|e| describe(&e))
    }
}

/// A fixed message per failure kind. Some keyring errors carry the stored bytes, so the
/// error itself is never formatted.
fn describe(error: &keyring::Error) -> SecretError {
    let message = match error {
        keyring::Error::PlatformFailure(_) | keyring::Error::NoStorageAccess(_) => {
            "The system keychain is unavailable. Unlock it (or sign in to the computer) and try again."
        }
        keyring::Error::BadEncoding(_) | keyring::Error::BadDataFormat(..) => {
            "The saved sign-in could not be read. Sign in to this account again."
        }
        _ => "The system keychain refused the request.",
    };
    SecretError::new(message)
}

impl SecretStore for KeyringEntries {
    fn get(&self, key: &str) -> Result<Option<Secret>, SecretError> {
        match self.entry(key)?.get_password() {
            Ok(value) => Ok(Some(Secret::new(value))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(e) => Err(describe(&e)),
        }
    }

    fn set(&self, key: &str, value: &Secret) -> Result<(), SecretError> {
        self.entry(key)?
            .set_password(value.expose())
            .map_err(|e| describe(&e))
    }

    fn delete(&self, key: &str) -> Result<(), SecretError> {
        match self.entry(key)?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(describe(&e)),
        }
    }
}
