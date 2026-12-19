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
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use nexus_auth::{AccountTarget, AuthError, CancelHandle, RevokeOutcome, SignInKind, sign_in_kind};
use nexus_core::accounts::{Account, AccountStore, StoreError};
use nexus_core::audit::{AuditEntry, AuditLog, DEFAULT_MAX_BYTES};
use nexus_core::catalog::{Catalog, Service, ServiceKind, normalize_service};
use nexus_core::config_dir::ConfigPaths;
use nexus_core::custom_services::{self, CatalogSource};
use nexus_core::policy::Mode;
use nexus_core::secrets::{Secret, SecretStore, secret_key};

use nexus_mcp::local::LocalAccess;

use crate::agents::{AgentEnv, AgentId, ConnState, Connection, DetectedAgent, detect};
use crate::connect::{self, Action, ConnectError, EntryState, Replace, Target};
use crate::model::{
    AUDIT_LIMIT, AgentChange, AgentFailure, AgentReport, AttemptInfo, ChangeKind, Effect,
    FailureKind, Msg, ResetReport, Revocation, RevokeResult, ServiceAction, ServiceInfo,
    ServiceRemoval, ServiceReport, ServicesLoaded, SignInFailure, SignInHow,
};
use crate::prefs::{self, Prefs};
use crate::server::{self, ServerStatus};
use crate::service::{ServiceControl, ServiceState};
use crate::signin::{Attempt, Fut, SignInDriver};
use crate::update::{self, Fetcher, UpdateCheck, UpdateConfig};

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
    fn services(&self) -> Vec<ServiceInfo> {
        self.load_services().services
    }
    /// The services as they are now (the file of added services is read again), and why
    /// the user's own were left out, if they were.
    fn load_services(&self) -> ServicesLoaded;
    /// Add a service by name and address. Returns it as the list shows it.
    fn add_service(&self, name: &str, url: &str) -> Result<ServiceInfo, String>;
    /// Remove an added service: its accounts first (each with its keychain entry), then
    /// the service itself.
    fn remove_service(&self, id: &str) -> ServiceRemoval;
    fn load_prefs(&self) -> Prefs;
    fn save_prefs(&self, prefs: &Prefs) -> Result<(), String>;
    fn load_accounts(&self) -> Result<Vec<Account>, String>;
    fn set_mode(&self, service: &str, label: &str, mode: Mode) -> Result<(), String>;
    /// Remove an account and its keychain entry, and keep the saved sign-in in memory so the
    /// provider can be asked to revoke it. Removing never waits on a provider: the answer
    /// is a ticket for [`Backend::revoke`], or what is already settled.
    fn remove_account(&self, service: &str, label: &str) -> Result<Revocation, String>;
    /// Ask the provider to revoke the sign-ins held under the tickets in `accounts`, and give
    /// an answer for every account (a settled one is passed through). Best effort, one short
    /// try each, never an error.
    fn revoke(
        self: Arc<Self>,
        accounts: Vec<(String, Revocation)>,
    ) -> Fut<Vec<(String, RevokeResult)>>;
    fn read_audit(&self) -> Vec<AuditEntry>;
    fn server_status(&self) -> ServerStatus;
    fn detect_agents(&self) -> Vec<DetectedAgent>;
    fn service_state(&self) -> ServiceState;
    /// Run one login-service action, waiting (a few seconds at most) for the server to answer
    /// when the action starts it.
    fn service_action(&self, action: ServiceAction) -> Result<ServiceReport, String>;
    /// Write Nexus into each agent's settings. The access token is read here, from
    /// `local-server.json`, and goes only into the settings files.
    fn connect_agents(&self, agents: &[AgentId], replace: bool) -> Vec<AgentReport>;
    fn disconnect_agent(&self, agent: AgentId) -> AgentReport;
    /// Ask whether a newer Nexus exists. Verifies the signed manifest; downloads nothing.
    fn check_updates(self: Arc<Self>) -> Fut<Result<UpdateCheck, String>>;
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
        Effect::LoadServices => {
            let loaded = blocking(&backend, |b| b.load_services()).await;
            loaded.map(Msg::ServicesLoaded)
        }
        Effect::AddService { name, url } => {
            let result = blocking(&backend, move |b| b.add_service(&name, &url))
                .await
                .unwrap_or_else(|| Err(BROKEN.to_string()));
            Some(Msg::ServiceAdded(result))
        }
        Effect::RemoveService { id } => {
            let name = backend
                .services()
                .into_iter()
                .find(|s| s.id == id)
                .map_or_else(|| id.clone(), |s| s.name);
            let (i, n) = (id.clone(), name.clone());
            let result = blocking(&backend, move |b| b.remove_service(&i))
                .await
                .unwrap_or_else(|| ServiceRemoval {
                    error: Some(BROKEN.to_string()),
                    ..ServiceRemoval::default()
                });
            Some(Msg::ServiceRemoved {
                id,
                name: n,
                result,
            })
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
        Effect::LoadService => {
            let state = blocking(&backend, |b| b.service_state()).await;
            Some(Msg::ServiceLoaded(state.unwrap_or_else(|| {
                ServiceState::Unavailable(BROKEN.to_string())
            })))
        }
        Effect::Service(action) => {
            let result = blocking(&backend, move |b| b.service_action(action))
                .await
                .unwrap_or_else(|| Err(BROKEN.to_string()));
            Some(Msg::ServiceDone { action, result })
        }
        Effect::ConnectAgents { agents, replace } => {
            let reports = blocking(&backend, move |b| b.connect_agents(&agents, replace))
                .await
                .unwrap_or_default();
            Some(Msg::AgentsChanged(reports))
        }
        Effect::CheckUpdates => Some(Msg::UpdatesChecked(backend.check_updates().await)),
        Effect::DisconnectAgent(agent) => {
            let report = blocking(&backend, move |b| b.disconnect_agent(agent)).await;
            Some(Msg::AgentsChanged(report.into_iter().collect()))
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
        Effect::Revoke {
            service_name,
            accounts,
        } => {
            let results = backend.revoke(accounts).await;
            Some(Msg::Revoked {
                service_name,
                results,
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
    /// The login service: the real one in a normal run, a fake in tests and `--demo`.
    pub service: Arc<dyn ServiceControl>,
    /// How long a service action that starts the server waits for it to answer.
    pub server_wait: Duration,
    /// Which key and address to check for updates, and how to fetch them.
    pub updates: UpdateConfig,
    pub fetcher: Arc<dyn Fetcher>,
    /// Whether this build has a GitHub App client id (GitHub sign-in needs one).
    pub github_ready: bool,
}

pub struct RealBackend {
    paths: ConfigPaths,
    /// Built-in services plus `added-services.json`, read again on every use.
    catalog: CatalogSource,
    secrets: Arc<dyn SecretStore>,
    signin: Arc<dyn SignInDriver>,
    opener: Arc<dyn LinkOpener>,
    clock: Arc<dyn Clock>,
    agents: AgentEnv,
    service: Arc<dyn ServiceControl>,
    server_wait: Duration,
    updates: UpdateConfig,
    fetcher: Arc<dyn Fetcher>,
    github_ready: bool,
    attempts: Mutex<HashMap<u64, Pending>>,
    /// Saved sign-ins of accounts just removed, waiting to be sent to their provider for
    /// revocation. In memory only, never in a message or an effect, gone once used.
    revocable: Mutex<HashMap<u64, (Service, Secret)>>,
    next_ticket: AtomicU64,
}

impl RealBackend {
    pub fn new(parts: Parts) -> RealBackend {
        RealBackend {
            catalog: CatalogSource::with_custom(parts.paths.clone()),
            paths: parts.paths,
            secrets: parts.secrets,
            signin: parts.signin,
            opener: parts.opener,
            clock: parts.clock,
            agents: parts.agents,
            service: parts.service,
            server_wait: parts.server_wait,
            updates: parts.updates,
            fetcher: parts.fetcher,
            github_ready: parts.github_ready,
            attempts: Mutex::new(HashMap::new()),
            revocable: Mutex::new(HashMap::new()),
            next_ticket: AtomicU64::new(1),
        }
    }

    fn revocable(&self) -> std::sync::MutexGuard<'_, HashMap<u64, (Service, Secret)>> {
        self.revocable
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Remove one account, deleting its keychain entry first (if the keychain refuses, the
    /// account stays and nothing else happens). What the keychain held is read before it is
    /// deleted, so the provider can be asked to revoke it afterwards.
    fn remove_one(
        &self,
        store: &mut AccountStore,
        service: &str,
        label: &str,
    ) -> Result<Revocation, StoreError> {
        let wanted = label.trim().to_lowercase();
        let saved = store
            .accounts()
            .iter()
            .find(|a| a.service == service && a.label.to_lowercase() == wanted)
            .and_then(|a| {
                self.secrets
                    .get(&secret_key(&a.service, &a.id))
                    .ok()
                    .flatten()
            });
        store.remove(&*self.secrets, service, label)?;
        Ok(self.revocation_of(service, saved))
    }

    /// What can be done about the provider's copy of a sign-in that was just deleted here.
    fn revocation_of(&self, service: &str, saved: Option<Secret>) -> Revocation {
        // GitHub's revoke calls need the app's client secret; a public device-flow client has
        // none, and Nexus does not embed one. The user does it on github.com.
        if service == "github" {
            return Revocation::Settled(RevokeResult::GithubManual);
        }
        let known = self.catalog.current().get(service).cloned();
        match (saved, known) {
            (Some(secret), Some(found)) => {
                let ticket = self.next_ticket.fetch_add(1, Ordering::SeqCst);
                self.revocable().insert(ticket, (found, secret));
                Revocation::Ask(ticket)
            }
            // No readable sign-in, or a service that is no longer known: nothing to send.
            _ => Revocation::Settled(RevokeResult::OnlyHere),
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

    /// Wait for the server to answer `/healthz`, for at most `server_wait`.
    fn wait_for_server(&self) -> bool {
        let give_up = std::time::Instant::now() + self.server_wait;
        loop {
            if server::probe(&self.paths, Duration::from_millis(400)).is_running() {
                return true;
            }
            if std::time::Instant::now() >= give_up {
                return false;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    fn connection_of(
        &self,
        agent: AgentId,
        url: Option<&str>,
        access: Option<&LocalAccess>,
    ) -> Connection {
        let target = match (url, access) {
            (Some(url), Some(access)) => Some(Target {
                url,
                token: access.token().expose(),
                now: 0,
            }),
            _ => None,
        };
        let file = connect::config_file(agent, &self.agents)
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        match connect::inspect(agent, &self.agents, target) {
            Ok(seen) => Connection {
                file: seen.file.display().to_string(),
                state: match seen.state {
                    EntryState::Absent => ConnState::NotConnected,
                    EntryState::Current => ConnState::Connected,
                    EntryState::Outdated => ConnState::NeedsUpdate,
                    EntryState::Other { what } => ConnState::Elsewhere { what },
                },
                project_entries: seen.project_entries,
                project_folders: folder_texts(&seen.project_folders),
            },
            Err(error) => Connection {
                file,
                state: ConnState::CannotEdit {
                    why: error.to_string(),
                },
                project_entries: 0,
                project_folders: Vec::new(),
            },
        }
    }
}

fn folder_texts(folders: &[PathBuf]) -> Vec<String> {
    folders.iter().map(|p| p.display().to_string()).collect()
}

fn change_of(change: connect::Change) -> AgentChange {
    AgentChange {
        kind: match change.action {
            Action::Added => ChangeKind::Added,
            Action::Updated => ChangeKind::Updated,
            Action::Replaced => ChangeKind::Replaced,
            Action::Removed => ChangeKind::Removed,
            Action::Unchanged => ChangeKind::Unchanged,
        },
        file: change.file.display().to_string(),
        backup: change.backup.map(|p| p.display().to_string()),
        project_entries: change.project_entries,
        project_folders: folder_texts(&change.project_folders),
    }
}

fn failure_of_connect(error: ConnectError) -> AgentFailure {
    match error {
        ConnectError::NeedsReplace { what } => AgentFailure::NeedsReplace { what },
        other => AgentFailure::Other(other.to_string()),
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

    fn load_services(&self) -> ServicesLoaded {
        let (catalog, problem) = self.catalog.reload();
        let built_in = Catalog::builtin();
        let services = catalog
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
                    custom: built_in.get(&service.id).is_none(),
                }
            })
            .collect();
        ServicesLoaded {
            services,
            problem: problem.map(|e| e.to_string()),
        }
    }

    fn add_service(&self, name: &str, url: &str) -> Result<ServiceInfo, String> {
        let added = custom_services::add(&self.paths, name, url).map_err(|e| e.to_string())?;
        self.load_services()
            .services
            .into_iter()
            .find(|s| s.id == added.id)
            .ok_or_else(|| "The service was saved but could not be read back.".to_string())
    }

    fn remove_service(&self, id: &str) -> ServiceRemoval {
        let mut removal = ServiceRemoval::default();
        let id = normalize_service(id);
        // Only a service the user added can be removed.
        match custom_services::load(&self.paths) {
            Ok(list) if list.iter().any(|s| s.id == id) => {}
            Ok(_) => {
                removal.error = Some("That service is not one you added.".to_string());
                return removal;
            }
            Err(e) => {
                removal.error = Some(e.to_string());
                return removal;
            }
        }
        // Accounts first: a keychain that refuses stops here, with the service still listed.
        let mut store = match self.store() {
            Ok(store) => store,
            Err(e) => {
                removal.error = Some(e);
                return removal;
            }
        };
        let labels: Vec<String> = store
            .accounts()
            .iter()
            .filter(|a| a.service == id)
            .map(|a| a.label.clone())
            .collect();
        for label in labels {
            match self.remove_one(&mut store, &id, &label) {
                Ok(revocation) => {
                    removal.revocations.push((label.clone(), revocation));
                    removal.removed_accounts.push(label);
                }
                Err(e) => {
                    removal.error = Some(format!(
                        "Could not remove the account {label}: {}",
                        store_text(e)
                    ));
                    return removal;
                }
            }
        }
        match custom_services::remove(&self.paths, &id) {
            Ok(_) => removal.entry_removed = true,
            Err(e) => removal.error = Some(e.to_string()),
        }
        removal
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

    fn remove_account(&self, service: &str, label: &str) -> Result<Revocation, String> {
        let service = normalize_service(service);
        let mut store = self.store()?;
        self.remove_one(&mut store, &service, label)
            .map_err(store_text)
    }

    fn revoke(
        self: Arc<Self>,
        accounts: Vec<(String, Revocation)>,
    ) -> Fut<Vec<(String, RevokeResult)>> {
        Box::pin(async move {
            let mut results = Vec::new();
            // One at a time: each has its own short limit, and the accounts are already
            // gone, so nothing waits on this but the notice.
            for (label, revocation) in accounts {
                let result = match revocation {
                    Revocation::Settled(result) => result,
                    Revocation::Ask(ticket) => {
                        let held = self.revocable().remove(&ticket);
                        match held {
                            None => RevokeResult::OnlyHere,
                            Some((service, record)) => {
                                match self.signin.revoke(service, record).await {
                                    RevokeOutcome::Revoked => RevokeResult::Revoked,
                                    RevokeOutcome::NotOffered => RevokeResult::NotOffered,
                                    RevokeOutcome::NoAnswer => RevokeResult::NoAnswer,
                                    RevokeOutcome::Refused => RevokeResult::OnlyHere,
                                }
                            }
                        }
                    }
                };
                results.push((label, result));
            }
            results
        })
    }

    fn read_audit(&self) -> Vec<AuditEntry> {
        AuditLog::new(self.paths.audit(), DEFAULT_MAX_BYTES).read_recent(AUDIT_LIMIT)
    }

    fn server_status(&self) -> ServerStatus {
        server::probe(&self.paths, Duration::from_millis(700))
    }

    fn detect_agents(&self) -> Vec<DetectedAgent> {
        let access = LocalAccess::load(&self.paths).ok().flatten();
        let url = access.as_ref().map(|a| a.url());
        let mut agents = detect(&self.agents);
        for agent in &mut agents {
            agent.connection = self.connection_of(agent.id, url.as_deref(), access.as_ref());
        }
        agents
    }

    fn service_state(&self) -> ServiceState {
        self.service.state()
    }

    fn service_action(&self, action: ServiceAction) -> Result<ServiceReport, String> {
        let running_now = || server::probe(&self.paths, Duration::from_millis(700)).is_running();
        match action {
            ServiceAction::SetUp => {
                // A server already running some other way would make a second copy fail
                // on its port: register without starting then.
                let start = !running_now();
                self.service.register(start)?;
            }
            ServiceAction::Update => {
                let was_running = matches!(
                    self.service.state(),
                    ServiceState::Registered { running: true, .. }
                );
                self.service.register(false)?;
                if was_running {
                    self.service.stop()?;
                    self.service.start()?;
                }
            }
            ServiceAction::Start => {
                // A second copy would fail to take the port and the service would sit in a
                // failed state while the page said "running", so refuse and say why.
                if running_now() {
                    return Err("A Nexus server is already running, started some other way. Stop that one first, then start the login service.".to_string());
                }
                self.service.start()?
            }
            ServiceAction::Stop => self.service.stop()?,
            ServiceAction::Remove => self.service.unregister()?,
        }
        let starts = matches!(
            action,
            ServiceAction::SetUp | ServiceAction::Start | ServiceAction::Update
        );
        Ok(ServiceReport {
            state: self.service.state(),
            server_up: if starts {
                self.wait_for_server()
            } else {
                running_now()
            },
        })
    }

    fn connect_agents(&self, agents: &[AgentId], replace: bool) -> Vec<AgentReport> {
        let access = match LocalAccess::load(&self.paths) {
            Ok(Some(access)) => access,
            Ok(None) | Err(_) => {
                return agents
                    .iter()
                    .map(|&agent| AgentReport {
                        agent,
                        result: Err(AgentFailure::Other(
                            "the Nexus server has not been set up yet".to_string(),
                        )),
                    })
                    .collect();
            }
        };
        let url = access.url();
        let target = Target {
            url: &url,
            token: access.token().expose(),
            now: self.clock.now_secs(),
        };
        let replace = if replace { Replace::Yes } else { Replace::No };
        agents
            .iter()
            .map(|&agent| AgentReport {
                agent,
                result: connect::connect(agent, &self.agents, target, replace)
                    .map(change_of)
                    .map_err(failure_of_connect),
            })
            .collect()
    }

    fn check_updates(self: Arc<Self>) -> Fut<Result<UpdateCheck, String>> {
        Box::pin(async move {
            update::check(&self.updates, update::CURRENT_VERSION, &*self.fetcher)
                .await
                .map_err(|error| error.to_string())
        })
    }

    fn disconnect_agent(&self, agent: AgentId) -> AgentReport {
        let result = match LocalAccess::load(&self.paths) {
            Ok(Some(access)) => {
                let url = access.url();
                connect::disconnect(
                    agent,
                    &self.agents,
                    Target {
                        url: &url,
                        token: access.token().expose(),
                        now: self.clock.now_secs(),
                    },
                )
                .map(change_of)
                .map_err(failure_of_connect)
            }
            Ok(None) | Err(_) => Err(AgentFailure::Other(
                "the Nexus server has not been set up, so Nexus cannot tell which entry is its own"
                    .to_string(),
            )),
        };
        AgentReport { agent, result }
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
            self.paths.dir().join("serve.log"),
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
            let catalog = self.catalog.current();
            let Some(found) = catalog.get(&service).cloned() else {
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
                    .check_new(&catalog, &found.id, &label)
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
                completed.save(&mut store, &this.catalog.current(), &*this.secrets, target)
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
