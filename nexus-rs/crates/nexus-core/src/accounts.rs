//! Accounts: which signed-in accounts exist for each service, and which one a call means.
//!
//! Two files in the config folder, both written atomically and `0600`:
//!
//! - `accounts.json`: `{"version":1,"accounts":[{"id","service","label"}]}`. A file that
//!   cannot be read is an error, never an empty list, and is never overwritten (that would
//!   orphan the keychain entries, which are keyed by account id).
//! - `modes.json`: `{"version":1,"modes":{"<account id>":"safe-writes"}}`. Only an exact
//!   `"safe-writes"` entry turns writes on. A missing, damaged or unclear file, or entry,
//!   means `read-only`, and never affects the account list.
//!
//! The server re-opens the store on every call, so a mode switched in the app applies to
//! the next call without a restart.

use std::collections::{BTreeSet, HashMap};
use std::fmt;
use std::io;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::catalog::{Catalog, normalize_service};
use crate::config_dir::ConfigPaths;
use crate::fsutil::{atomic_write, create_private_dir_all, random_hex};
use crate::policy::Mode;
use crate::secrets::{SecretError, SecretStore, secret_key};

const FILE_VERSION: u64 = 1;
const MAX_LABEL_CHARS: usize = 64;

/// One signed-in account. It holds no credential: that is in the keychain under
/// `account:<service>:<id>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Account {
    /// Random and stable; renaming the label never changes it.
    pub id: String,
    /// Lowercase service id.
    pub service: String,
    /// What the agent names. Unique per service, ignoring case.
    pub label: String,
    pub mode: Mode,
}

#[derive(Serialize, Deserialize)]
struct StoredAccount {
    id: String,
    service: String,
    label: String,
}

#[derive(Serialize, Deserialize)]
struct AccountsFile {
    version: u64,
    accounts: Vec<StoredAccount>,
}

#[derive(Debug)]
pub enum StoreError {
    /// `accounts.json` exists but cannot be trusted. Nothing is changed or overwritten.
    Damaged(String),
    Io(io::Error),
    UnknownService(String),
    InvalidLabel(String),
    DuplicateLabel(String),
    NotFound(String),
    Secret(SecretError),
}

impl fmt::Display for StoreError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StoreError::Damaged(why) => write!(
                f,
                "Nexus could not read its account list ({why}). Open Nexus to fix it; nothing was changed."
            ),
            StoreError::Io(e) => write!(f, "Nexus could not save its files: {e}"),
            StoreError::UnknownService(s) => {
                write!(f, "Nexus does not know a service called '{s}'")
            }
            StoreError::InvalidLabel(why) => f.write_str(why),
            StoreError::DuplicateLabel(l) => {
                write!(f, "this service already has an account called '{l}'")
            }
            StoreError::NotFound(what) => write!(f, "no such account: {what}"),
            StoreError::Secret(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for StoreError {}

impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        StoreError::Io(e)
    }
}

impl From<SecretError> for StoreError {
    fn from(e: SecretError) -> Self {
        StoreError::Secret(e)
    }
}

/// Why a call could not be matched to exactly one account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolveError {
    UnknownService {
        service: String,
        with_accounts: Vec<String>,
    },
    UnknownAccount {
        service: String,
        named: String,
        labels: Vec<String>,
    },
    Ambiguous {
        service: String,
        labels: Vec<String>,
    },
    NoAccount {
        service: String,
    },
}

fn list(items: &[String]) -> String {
    items.join(", ")
}

impl ResolveError {
    /// A sentence the agent can relay to the user. It lists the valid choices.
    pub fn reason(&self) -> String {
        match self {
            ResolveError::UnknownService {
                service,
                with_accounts,
            } if with_accounts.is_empty() => {
                format!(
                    "Nexus does not know a service called '{service}', and no accounts have been added yet. Open Nexus and add one."
                )
            }
            ResolveError::UnknownService {
                service,
                with_accounts,
            } => {
                format!(
                    "Nexus does not know a service called '{service}'. Services with an account: {}.",
                    list(with_accounts)
                )
            }
            ResolveError::UnknownAccount {
                service,
                named,
                labels,
            } => {
                format!(
                    "{service} has no account called '{named}'. Its accounts: {}. Name one of them in the call.",
                    list(labels)
                )
            }
            ResolveError::Ambiguous { service, labels } => format!(
                "{service} has {} accounts ({}) and this call did not name one. Add the account's label to the call.",
                labels.len(),
                list(labels)
            ),
            ResolveError::NoAccount { service } => {
                format!(
                    "No account has been added for {service} yet. Ask the user to open Nexus and add one; an agent cannot add an account itself."
                )
            }
        }
    }
}

impl fmt::Display for ResolveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reason())
    }
}

impl std::error::Error for ResolveError {}

fn label_key(label: &str) -> String {
    label.trim().to_lowercase()
}

/// Agent-supplied text goes into messages and logs: keep it short and on one line.
pub(crate) fn tidy(text: &str, max_chars: usize) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max_chars)
        .collect()
}

fn check_label(raw: &str) -> Result<String, StoreError> {
    let label = raw.trim();
    if label.is_empty() {
        return Err(StoreError::InvalidLabel(
            "an account needs a name".to_string(),
        ));
    }
    if label.chars().count() > MAX_LABEL_CHARS {
        return Err(StoreError::InvalidLabel(format!(
            "an account name can have at most {MAX_LABEL_CHARS} characters"
        )));
    }
    if label.chars().any(char::is_control) {
        return Err(StoreError::InvalidLabel(
            "an account name cannot contain line breaks or control characters".to_string(),
        ));
    }
    Ok(label.to_string())
}

/// The ids switched to safe-writes, read leniently: anything unclear yields no entry.
fn read_safe_writes(paths: &ConfigPaths) -> BTreeSet<String> {
    let Ok(text) = std::fs::read_to_string(paths.modes()) else {
        return BTreeSet::new();
    };
    let Ok(value) = serde_json::from_str::<Value>(&text) else {
        return BTreeSet::new();
    };
    if value.get("version").and_then(Value::as_u64) != Some(FILE_VERSION) {
        return BTreeSet::new();
    }
    let Some(modes) = value.get("modes").and_then(Value::as_object) else {
        return BTreeSet::new();
    };
    modes
        .iter()
        .filter(|(_, mode)| Mode::from_stored(mode) == Mode::SafeWrites)
        .map(|(id, _)| id.clone())
        .collect()
}

fn write_safe_writes(paths: &ConfigPaths, ids: &BTreeSet<String>) -> Result<(), StoreError> {
    let modes: HashMap<&String, &str> = ids
        .iter()
        .map(|id| (id, Mode::SafeWrites.as_str()))
        .collect();
    let body = serde_json::to_vec_pretty(&json!({ "version": FILE_VERSION, "modes": modes }))
        .map_err(|e| io::Error::other(e.to_string()))?;
    create_private_dir_all(&paths.dir())?;
    atomic_write(&paths.modes(), &body)?;
    Ok(())
}

pub struct AccountStore {
    paths: ConfigPaths,
    accounts: Vec<Account>,
}

impl AccountStore {
    /// Read the store. A missing `accounts.json` is an empty store; a damaged one is
    /// [`StoreError::Damaged`]. A damaged `modes.json` only means everything is read-only.
    pub fn open(paths: &ConfigPaths) -> Result<AccountStore, StoreError> {
        let stored = match std::fs::read_to_string(paths.accounts()) {
            Ok(text) => {
                let file: AccountsFile = serde_json::from_str(&text)
                    .map_err(|_| StoreError::Damaged("accounts.json is not valid".to_string()))?;
                if file.version != FILE_VERSION {
                    return Err(StoreError::Damaged(
                        "accounts.json is from a different version of Nexus".to_string(),
                    ));
                }
                file.accounts
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(StoreError::Io(e)),
        };
        let safe = read_safe_writes(paths);
        let mut seen_ids = BTreeSet::new();
        let mut seen_labels = BTreeSet::new();
        let mut accounts = Vec::with_capacity(stored.len());
        for a in stored {
            let unique = !a.id.is_empty()
                && seen_ids.insert(a.id.clone())
                && seen_labels.insert((a.service.clone(), label_key(&a.label)));
            if !unique {
                return Err(StoreError::Damaged(
                    "accounts.json lists the same account twice".to_string(),
                ));
            }
            let mode = if safe.contains(&a.id) {
                Mode::SafeWrites
            } else {
                Mode::ReadOnly
            };
            accounts.push(Account {
                id: a.id,
                service: a.service,
                label: a.label,
                mode,
            });
        }
        Ok(AccountStore {
            paths: paths.clone(),
            accounts,
        })
    }

    pub fn accounts(&self) -> &[Account] {
        &self.accounts
    }

    fn save_accounts(&self) -> Result<(), StoreError> {
        let file = AccountsFile {
            version: FILE_VERSION,
            accounts: self
                .accounts
                .iter()
                .map(|a| StoredAccount {
                    id: a.id.clone(),
                    service: a.service.clone(),
                    label: a.label.clone(),
                })
                .collect(),
        };
        let body = serde_json::to_vec_pretty(&file).map_err(|e| io::Error::other(e.to_string()))?;
        create_private_dir_all(&self.paths.dir())?;
        atomic_write(&self.paths.accounts(), &body)?;
        Ok(())
    }

    fn position(&self, service: &str, label: &str) -> Option<usize> {
        let (service, key) = (normalize_service(service), label_key(label));
        self.accounts
            .iter()
            .position(|a| a.service == service && label_key(&a.label) == key)
    }

    /// Would [`AccountStore::add`] accept this service and label? Changes nothing. The app
    /// asks before sending the user to a sign-in page, so a taken or invalid label is
    /// found out before the sign-in, not after it.
    pub fn check_new(
        &self,
        catalog: &Catalog,
        service: &str,
        label: &str,
    ) -> Result<(), StoreError> {
        self.validate_new(catalog, service, label).map(|_| ())
    }

    fn validate_new(
        &self,
        catalog: &Catalog,
        service: &str,
        label: &str,
    ) -> Result<(String, String), StoreError> {
        let service = catalog
            .get(service)
            .map(|s| s.id.clone())
            .ok_or_else(|| StoreError::UnknownService(tidy(service.trim(), 64)))?;
        let label = check_label(label)?;
        if self.position(&service, &label).is_some() {
            return Err(StoreError::DuplicateLabel(label));
        }
        Ok((service, label))
    }

    /// Add an account in `read-only` mode with a fresh random id. Does not store a
    /// credential: signing in does that.
    pub fn add(
        &mut self,
        catalog: &Catalog,
        service: &str,
        label: &str,
    ) -> Result<Account, StoreError> {
        let (service, label) = self.validate_new(catalog, service, label)?;
        let account = Account {
            id: format!("acc_{}", random_hex(16)?),
            service,
            label,
            mode: Mode::ReadOnly,
        };
        self.accounts.push(account.clone());
        if let Err(e) = self.save_accounts() {
            self.accounts.pop();
            return Err(e);
        }
        Ok(account)
    }

    /// Change a label. The id, and so the keychain entry, stays.
    pub fn rename(
        &mut self,
        service: &str,
        label: &str,
        new_label: &str,
    ) -> Result<(), StoreError> {
        let index = self
            .position(service, label)
            .ok_or_else(|| StoreError::NotFound(label.trim().to_string()))?;
        let new_label = check_label(new_label)?;
        if self
            .position(service, &new_label)
            .is_some_and(|other| other != index)
        {
            return Err(StoreError::DuplicateLabel(new_label));
        }
        let old = std::mem::replace(&mut self.accounts[index].label, new_label);
        if let Err(e) = self.save_accounts() {
            self.accounts[index].label = old;
            return Err(e);
        }
        Ok(())
    }

    /// Switch an account's mode. Only the app calls this.
    pub fn set_mode(&mut self, service: &str, label: &str, mode: Mode) -> Result<(), StoreError> {
        let index = self
            .position(service, label)
            .ok_or_else(|| StoreError::NotFound(label.trim().to_string()))?;
        let mut ids = read_safe_writes(&self.paths);
        let id = self.accounts[index].id.clone();
        match mode {
            Mode::SafeWrites => ids.insert(id),
            Mode::ReadOnly => ids.remove(&id),
        };
        write_safe_writes(&self.paths, &ids)?;
        self.accounts[index].mode = mode;
        Ok(())
    }

    /// Remove an account and delete its keychain entry. The credential goes first: if
    /// the keychain refuses, the account stays so the user can try again.
    pub fn remove(
        &mut self,
        secrets: &dyn SecretStore,
        service: &str,
        label: &str,
    ) -> Result<Account, StoreError> {
        let index = self
            .position(service, label)
            .ok_or_else(|| StoreError::NotFound(label.trim().to_string()))?;
        let account = self.accounts[index].clone();
        secrets.delete(&secret_key(&account.service, &account.id))?;
        self.accounts.remove(index);
        if let Err(e) = self.save_accounts() {
            self.accounts.insert(index, account);
            return Err(e);
        }
        let mut ids = read_safe_writes(&self.paths);
        if ids.remove(&account.id) {
            let _ = write_safe_writes(&self.paths, &ids); // a leftover entry is harmless: ids are never reused
        }
        Ok(account)
    }

    /// Find the one account a call means, or say why there is not exactly one.
    ///
    /// A named label picks that account (ignoring case); a bare service name never does.
    /// With no name, a service with exactly one account uses it.
    pub fn resolve(
        &self,
        catalog: &Catalog,
        service: &str,
        label: Option<&str>,
    ) -> Result<&Account, ResolveError> {
        let id = normalize_service(service);
        if catalog.get(&id).is_none() {
            let with_accounts: BTreeSet<String> =
                self.accounts.iter().map(|a| a.service.clone()).collect();
            return Err(ResolveError::UnknownService {
                service: tidy(&id, 64),
                with_accounts: with_accounts.into_iter().collect(),
            });
        }
        let mine: Vec<&Account> = self.accounts.iter().filter(|a| a.service == id).collect();
        if mine.is_empty() {
            return Err(ResolveError::NoAccount { service: id });
        }
        let mut labels: Vec<String> = mine.iter().map(|a| a.label.clone()).collect();
        labels.sort_by_key(|l| label_key(l));
        match label {
            Some(named) => {
                let key = label_key(named);
                mine.iter()
                    .find(|a| label_key(&a.label) == key)
                    .copied()
                    .ok_or_else(|| ResolveError::UnknownAccount {
                        service: id,
                        named: tidy(named.trim(), 64),
                        labels,
                    })
            }
            None if mine.len() == 1 => Ok(mine[0]),
            None => Err(ResolveError::Ambiguous {
                service: id,
                labels,
            }),
        }
    }
}
