//! Credentials live in the OS keychain, never in a Nexus file.
//!
//! Key format: `account:<service>:<account_id>`; the value is the token JSON. The id is
//! random and stable, so renaming an account's label never orphans its entry.
//!
//! Nothing here derives `Debug` on a type that holds a secret, and [`Secret`] prints as
//! `Secret([redacted])`, so a stray `{:?}` in a log line cannot leak a token.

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

/// The OS keychain: Secret Service on Linux, Keychain on macOS, Credential Manager on
/// Windows. None of these gives per-app access control on Linux or Windows, so this
/// protects against other users and stolen disks, not a hostile process of the same user.
pub struct KeyringSecretStore {
    service: String,
}

impl KeyringSecretStore {
    pub fn new() -> Self {
        Self::with_service(KEYRING_SERVICE)
    }

    pub fn with_service(service: impl Into<String>) -> Self {
        KeyringSecretStore {
            service: service.into(),
        }
    }

    fn entry(&self, key: &str) -> Result<keyring::Entry, SecretError> {
        keyring::Entry::new(&self.service, key).map_err(|e| describe(&e))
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

impl SecretStore for KeyringSecretStore {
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
