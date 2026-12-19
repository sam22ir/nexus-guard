//! Everything the panel does that touches the world, behind one trait, and the function
//! that turns an [`Effect`] into the [`Msg`] that reports how it went.
//!
//! [`RealBackend`] works on the real config folder, the real keychain and `nexus-auth`. Its
//! parts are injected (the secret store, the sign-in driver, the clock, the link opener and
//! where to look for agents), so tests build one over a temporary folder, the in-memory
//! keychain and a pretend provider.
//!
//! Keychain and file work always runs inside `spawn_blocking` (see [`run_effect`]): on Linux
//! a keychain call is a blocking D-Bus request that can wait on an unlock prompt, and it
//! must never stall the window.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nexus_auth::{AccountTarget, AuthError, CancelHandle, SignInKind, sign_in_kind};
use nexus_core::accounts::{Account, AccountStore, StoreError};
use nexus_core::audit::{AuditEntry, AuditLog, DEFAULT_MAX_BYTES};
use nexus_core::catalog::{Catalog, ServiceKind};
use nexus_core::config_dir::ConfigPaths;
use nexus_core::policy::Mode;
use nexus_core::secrets::SecretStore;

use crate::agents::{AgentEnv, DetectedAgent, detect};
use crate::model::{
    AUDIT_LIMIT, AttemptInfo, Effect, FailureKind, Msg, ResetReport, ServiceInfo, SignInFailure,
    SignInHow,
};
use crate::prefs::{self, Prefs};
use crate::server::{self, ServerStatus};
use crate::signin::{Attempt, Fut, SignInDriver};

pub trait Clock: Send + Sync {
    fn now_secs(&self) -> u64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_secs(&self) -> u64 {
        nexus_auth::now_secs()
    }
}

/// Opens a link in the system browser. The panel does this itself; `nexus-auth` never does.
pub trait LinkOpener: Send + Sync {
    fn open(&self, url: &str) -> Result<(), String>;
}

/// Opens `https` links only, and nothing else, whatever string it is handed.
pub struct SystemOpener;

impl LinkOpener for SystemOpener {
    fn open(&self, url: &str) -> Result<(), String> {
        if !url.starts_with("https://") || url.chars().any(|c| c.is_control() || c == ' ') {
            return Err("Nexus only opens https links.".to_string());
        }
        open::that_detached(url)
            .map_err(|_| "Could not open the browser. Use Copy link instead.".to_string())
    }
}

pub trait Backend: Send + Sync + 'static {
    fn now_secs(&self) -> u64;
    fn config_dir(&self) -> PathBuf;
    fn services(&self) -> Vec<ServiceInfo>;
    fn load_prefs(&self) -> Prefs;
    fn save_prefs(&self, prefs: &Prefs) -> Result<(), String>;
    fn load_accounts(&self) -> Result<Vec<Account>, String>;
    fn set_mode(&self, service: &str, label: &str, mode: Mode) -> Result<(), String>;
    fn remove_account(&self, service: &str, label: &str) -> Result<(), String>;
    fn read_audit(&self) -> Vec<AuditEntry>;
    fn server_status(&self) -> ServerStatus;
    fn detect_agents(&self) -> Vec<DetectedAgent>;
    fn reset(&self) -> Result<ResetReport, String>;
    fn open_url(&self, url: &str) -> Result<(), String>;

    /// Find the sign-in page (or the device code) and keep the attempt under `req`.
    fn begin_sign_in(
        self: Arc<Self>,
        req: u64,
        service: String,
        label: String,
        existing: bool,
    ) -> Fut<Result<AttemptInfo, String>>;
    /// Wait for the attempt kept under `req`, then save the account.
    fn wait_sign_in(
        self: Arc<Self>,
        req: u64,
        label: String,
        existing: bool,
        deadline: Duration,
    ) -> Fut<Result<Account, SignInFailure>>;
    /// Stop the attempt under `req`, if there is one. Safe to call twice or too late.
    fn cancel_sign_in(&self, req: u64);
}

/// Run one effect and report the result as a message. `Effect::Copy` is the window's own
/// job and returns `None` here.
pub async fn run_effect(backend: Arc<dyn Backend>, effect: Effect) -> Option<Msg> {
    const BROKEN: &str = "Something went wrong inside Nexus. Try again.";
    match effect {
        Effect::LoadAccounts => {
            let result = blocking(&backend, |b| b.load_accounts())
                .await
                .unwrap_or_else(|| Err(BROKEN.to_string()));
            Some(Msg::AccountsLoaded(result))
        }
        Effect::LoadAudit => {
            let entries = blocking(&backend, |b| b.read_audit()).await;
            Some(Msg::AuditLoaded(entries.unwrap_or_default()))
        }
        Effect::LoadServer => {
            let status = blocking(&backend, |b| b.server_status()).await;
            Some(Msg::ServerLoaded(status.unwrap_or_else(|| {
                ServerStatus::Unreadable(BROKEN.to_string())
            })))
        }
        Effect::LoadAgents => {
            let agents = blocking(&backend, |b| b.detect_agents()).await;
            Some(Msg::AgentsLoaded(agents.unwrap_or_default()))
        }
        Effect::SetMode {
            service,
            label,
            mode,
        } => {
            let (s, l) = (service.clone(), label.clone());
            let result = blocking(&backend, move |b| b.set_mode(&s, &l, mode))
                .await
                .unwrap_or_else(|| Err(BROKEN.to_string()));
            Some(Msg::ModeChanged {
                service,
                label,
                mode,
                result,
            })
        }
        Effect::RemoveAccount { service, label } => {
            let (s, l) = (service.clone(), label.clone());
            let result = blocking(&backend, move |b| b.remove_account(&s, &l))
                .await
                .unwrap_or_else(|| Err(BROKEN.to_string()));
            Some(Msg::Removed {
                service,
                label,
                result,
            })
        }
        Effect::BeginSignIn {
            req,
            service,
            label,
            existing,
        } => {
            let result = backend.begin_sign_in(req, service, label, existing).await;
            Some(Msg::SignInBegun { req, result })
        }
        Effect::WaitSignIn {
            req,
            label,
            existing,
            deadline_secs,
        } => {
            let deadline = Duration::from_secs(deadline_secs);
            let result = backend.wait_sign_in(req, label, existing, deadline).await;
            Some(Msg::SignInFinished { req, result })
        }
        Effect::CancelSignIn { req } => {
            backend.cancel_sign_in(req);
            None
        }
        Effect::OpenUrl(url) => {
            // The link is not echoed into the message if it fails.
            let result = blocking(&backend, move |b| b.open_url(url.expose())).await;
            match result {
                Some(Ok(())) => None,
                Some(Err(message)) => Some(Msg::LinkFailed(message)),
                None => Some(Msg::LinkFailed(BROKEN.to_string())),
            }
        }
        Effect::Copy(_) => None,
        Effect::SavePrefs(prefs) => {
            let saved = blocking(&backend, move |b| b.save_prefs(&prefs)).await;
            match saved {
                Some(Err(message)) => Some(Msg::LinkFailed(message)),
                _ => None,
            }
        }
        Effect::Reset => {
            let result = blocking(&backend, |b| b.reset())
                .await
                .unwrap_or_else(|| Err(BROKEN.to_string()));
            Some(Msg::ResetDone(result))
        }
    }
}

/// Run `work` on a blocking thread. `None` means the thread panicked.
async fn blocking<T: Send + 'static>(
    backend: &Arc<dyn Backend>,
    work: impl FnOnce(&dyn Backend) -> T + Send + 'static,
) -> Option<T> {
    let backend = backend.clone();
    tokio::task::spawn_blocking(move || work(&*backend))
        .await
        .ok()
}

struct Pending {
    cancel: CancelHandle,
    attempt: Option<Box<dyn Attempt>>,
}

/// The parts a [`RealBackend`] is built from.
pub struct Parts {
    pub paths: ConfigPaths,
    pub secrets: Arc<dyn SecretStore>,
    pub signin: Arc<dyn SignInDriver>,
    pub opener: Arc<dyn LinkOpener>,
    pub clock: Arc<dyn Clock>,
    pub agents: AgentEnv,
    /// Whether this build has a GitHub App client id (GitHub sign-in needs one).
    pub github_ready: bool,
}

pub struct RealBackend {
    paths: ConfigPaths,
    catalog: Catalog,
    secrets: Arc<dyn SecretStore>,
    signin: Arc<dyn SignInDriver>,
    opener: Arc<dyn LinkOpener>,
    clock: Arc<dyn Clock>,
    agents: AgentEnv,
    github_ready: bool,
    attempts: Mutex<HashMap<u64, Pending>>,
}

impl RealBackend {
    pub fn new(parts: Parts) -> RealBackend {
        RealBackend {
            paths: parts.paths,
            catalog: Catalog::builtin(),
            secrets: parts.secrets,
            signin: parts.signin,
            opener: parts.opener,
            clock: parts.clock,
            agents: parts.agents,
            github_ready: parts.github_ready,
            attempts: Mutex::new(HashMap::new()),
        }
    }

    fn attempts(&self) -> std::sync::MutexGuard<'_, HashMap<u64, Pending>> {
        self.attempts
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn store(&self) -> Result<AccountStore, String> {
        AccountStore::open(&self.paths).map_err(store_text)
    }
}

fn store_text(error: StoreError) -> String {
    error.to_string()
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.split("://").nth(1)?;
    let host = rest.split(['/', '?', '#']).next()?;
    let host = host.rsplit('@').next()?.split(':').next()?;
    (!host.is_empty()).then(|| host.to_string())
}

fn failure_of(error: &AuthError) -> SignInFailure {
    let kind = match error {
        AuthError::Cancelled => FailureKind::Cancelled,
        AuthError::TimedOut | AuthError::Expired => FailureKind::TimedOut,
        _ => FailureKind::Other,
    };
    SignInFailure {
        kind,
        message: error.to_string(),
    }
}

impl Backend for RealBackend {
    fn now_secs(&self) -> u64 {
        self.clock.now_secs()
    }

    fn config_dir(&self) -> PathBuf {
        self.paths.dir()
    }

    fn services(&self) -> Vec<ServiceInfo> {
        self.catalog
            .services()
            .map(|service| {
                let how = match sign_in_kind(service) {
                    Some(SignInKind::Browser) => SignInHow::Browser,
                    Some(SignInKind::DeviceCode) => SignInHow::DeviceCode,
                    None => SignInHow::None,
                };
                let unavailable = match (&service.kind, how) {
                    (ServiceKind::NoAddress, _) | (_, SignInHow::None) => Some(
                        "This service has no address, so Nexus never contacts it and there is nothing to sign in to."
                            .to_string(),
                    ),
                    (_, SignInHow::DeviceCode) if !self.github_ready => Some(
                        "This build of Nexus is not set up for GitHub sign-in (it has no GitHub App client id)."
                            .to_string(),
                    ),
                    _ => None,
                };
                ServiceInfo {
                    id: service.id.clone(),
                    name: service.name.clone(),
                    how,
                    host: service.upstream_url().and_then(host_of),
                    unavailable,
                }
            })
            .collect()
    }

    fn load_prefs(&self) -> Prefs {
        prefs::load(&self.paths)
    }

    fn save_prefs(&self, value: &Prefs) -> Result<(), String> {
        prefs::save(&self.paths, value)
    }

    fn load_accounts(&self) -> Result<Vec<Account>, String> {
        Ok(self.store()?.accounts().to_vec())
    }

    fn set_mode(&self, service: &str, label: &str, mode: Mode) -> Result<(), String> {
        self.store()?
            .set_mode(service, label, mode)
            .map_err(store_text)
    }

    fn remove_account(&self, service: &str, label: &str) -> Result<(), String> {
        self.store()?
            .remove(&*self.secrets, service, label)
            .map(|_| ())
            .map_err(store_text)
    }

    fn read_audit(&self) -> Vec<AuditEntry> {
        AuditLog::new(self.paths.audit(), DEFAULT_MAX_BYTES).read_recent(AUDIT_LIMIT)
    }

    fn server_status(&self) -> ServerStatus {
        server::probe(&self.paths, Duration::from_millis(700))
    }

    fn detect_agents(&self) -> Vec<DetectedAgent> {
        detect(&self.agents)
    }

    fn reset(&self) -> Result<ResetReport, String> {
        // Accounts first, so a keychain that refuses stops the reset with everything else
        // still in place and the user can try again. A damaged account list cannot be read,
        // so the keychain entries it named cannot be found: the files are still cleared, and
        // the message says so.
        let mut removed = 0;
        let mut unlisted = false;
        match AccountStore::open(&self.paths) {
            Ok(mut store) => {
                for account in store.accounts().to_vec() {
                    store
                        .remove(&*self.secrets, &account.service, &account.label)
                        .map_err(store_text)?;
                    removed += 1;
                }
            }
            Err(StoreError::Damaged(_)) => unlisted = true,
            Err(e) => return Err(store_text(e)),
        }
        let audit = self.paths.audit();
        let mut rotated = audit.clone().into_os_string();
        rotated.push(".1");
        for file in [
            self.paths.accounts(),
            self.paths.modes(),
            audit,
            PathBuf::from(rotated),
            self.paths.custom_services(),
            prefs::prefs_path(&self.paths),
        ] {
            match std::fs::remove_file(&file) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("Could not delete a file in the Nexus folder: {e}")),
            }
        }
        if unlisted {
            return Err(
                "The account list was damaged, so the saved sign-ins in the keychain could not be found and were left. The Nexus files were cleared."
                    .to_string(),
            );
        }
        Ok(ResetReport {
            accounts_removed: removed,
        })
    }

    fn open_url(&self, url: &str) -> Result<(), String> {
        self.opener.open(url)
    }

    fn begin_sign_in(
        self: Arc<Self>,
        req: u64,
        service: String,
        label: String,
        existing: bool,
    ) -> Fut<Result<AttemptInfo, String>> {
        Box::pin(async move {
            let Some(found) = self.catalog.get(&service).cloned() else {
                return Err("Nexus does not know that service.".to_string());
            };
            // Find a taken or invalid name before sending the user to a browser.
            let store = self.store()?;
            if existing {
                let wanted = label.trim().to_lowercase();
                if !store
                    .accounts()
                    .iter()
                    .any(|a| a.service == found.id && a.label.to_lowercase() == wanted)
                {
                    return Err("That account no longer exists.".to_string());
                }
            } else {
                store
                    .check_new(&self.catalog, &found.id, &label)
                    .map_err(store_text)?;
            }
            let attempt = self.signin.begin(found).await.map_err(|e| e.to_string())?;
            let info = attempt.info();
            self.attempts().insert(
                req,
                Pending {
                    cancel: attempt.cancel_handle(),
                    attempt: Some(attempt),
                },
            );
            Ok(info)
        })
    }

    fn wait_sign_in(
        self: Arc<Self>,
        req: u64,
        label: String,
        existing: bool,
        deadline: Duration,
    ) -> Fut<Result<Account, SignInFailure>> {
        Box::pin(async move {
            let attempt = self.attempts().get_mut(&req).and_then(|p| p.attempt.take());
            let Some(attempt) = attempt else {
                self.attempts().remove(&req);
                return Err(SignInFailure {
                    kind: FailureKind::Cancelled,
                    message: "This sign-in is no longer active.".to_string(),
                });
            };
            let waited = attempt.wait(deadline).await;
            self.attempts().remove(&req);
            let completed = waited.map_err(|e| failure_of(&e))?;
            let this = self.clone();
            let saved = tokio::task::spawn_blocking(move || {
                let mut store = AccountStore::open(&this.paths)?;
                let target = if existing {
                    AccountTarget::Existing { label: &label }
                } else {
                    AccountTarget::New { label: &label }
                };
                completed.save(&mut store, &this.catalog, &*this.secrets, target)
            })
            .await;
            match saved {
                Ok(Ok(account)) => Ok(account),
                Ok(Err(e)) => Err(failure_of(&e)),
                Err(_) => Err(SignInFailure {
                    kind: FailureKind::Other,
                    message: "Saving the account failed. Try again.".to_string(),
                }),
            }
        })
    }

    fn cancel_sign_in(&self, req: u64) {
        let mut attempts = self.attempts();
        if let Some(pending) = attempts.get(&req) {
            pending.cancel.cancel();
            // Never waited on: nothing will clear it later.
            if pending.attempt.is_some() {
                attempts.remove(&req);
            }
        }
    }
}
