//! The control panel's state and the one function that changes it.
//!
//! [`update`] is plain Rust: it takes the model, a message and the current time, changes the
//! model and returns the [`Effect`]s to run (read a file, call the keychain, open a link). It
//! never touches the disk, the network, the clock or a window, so every rule of the panel is
//! tested without a display. The iced shell (`ui`) turns effects into tasks and task results
//! back into messages.
//!
//! No message or effect holds a type that carries a token, authorization code or verifier:
//! sign-in handles stay inside the backend, keyed by the attempt number, and links and codes
//! travel as [`Hidden`], which prints as a placeholder.

use std::collections::BTreeSet;

use nexus_core::accounts::Account;
use nexus_core::audit::AuditEntry;
use nexus_core::policy::{Mode, Verdict};

use crate::agents::{AgentId, ConnState, DetectedAgent, TOKEN_PLACEHOLDER, snippet};
use crate::hidden::Hidden;
use crate::prefs::{Prefs, ThemePref};
use crate::server::ServerStatus;
use crate::service::ServiceState;
use crate::update::UpdateCheck;

/// How long the browser has to come back. One number for the backend's wait and for the
/// countdown the model shows.
pub const BROWSER_SIGN_IN_SECS: u64 = 300;
/// The model gives up this long after the deadline if the backend has not reported, so a
/// stuck wait can never leave the dialog open for good.
pub const DEADLINE_GRACE_SECS: u64 = 3;
/// The most recent audit lines kept in memory.
pub const AUDIT_LIMIT: usize = 2000;
const MAX_LABEL_CHARS: usize = 64;
const NO_SERVER: &str = "The Nexus server has not been set up yet. Set it up first (the Server section of Agents), then connect.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Screen {
    FirstRun,
    Services,
    Activity,
    Agents,
    Settings,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SignInHow {
    /// Open the provider's page in the browser and wait for it to come back.
    Browser,
    /// Show a short code to type in at the provider (GitHub).
    DeviceCode,
    /// No address: Nexus never contacts it, so there is nothing to sign in to.
    None,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceInfo {
    pub id: String,
    pub name: String,
    pub how: SignInHow,
    /// The host Nexus talks to, for display.
    pub host: Option<String>,
    /// Why "Add account" is not available, if it is not.
    pub unavailable: Option<String>,
    /// Added by the user (and so removable), not one Nexus ships with.
    pub custom: bool,
}

/// The services list as the backend reads it now, and why the user's own services were
/// left out of it, if they were (a damaged `added-services.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServicesLoaded {
    pub services: Vec<ServiceInfo>,
    pub problem: Option<String>,
}

/// What removing an added service did. Accounts go first, one by one; the service entry
/// goes only after every account is gone, so a keychain that refuses leaves a service the
/// panel still lists and can retry.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ServiceRemoval {
    /// Labels of the accounts that were removed (each with its keychain entry).
    pub removed_accounts: Vec<String>,
    /// For each removed account, what happens to the provider's copy of its sign-in.
    pub revocations: Vec<(String, Revocation)>,
    /// Why it stopped, in plain words, if it did.
    pub error: Option<String>,
    /// The service itself is no longer in `added-services.json`.
    pub entry_removed: bool,
}

/// Where GitHub lists the apps a person has signed in to. Nexus cannot revoke a GitHub
/// sign-in itself (that call needs the app's client secret, which a public client does not
/// have), so removing a GitHub account points here.
pub const GITHUB_AUTHORIZED_APPS: &str = "https://github.com/settings/apps/authorized";

/// What removing an account did about the provider's own copy of its sign-in. The account
/// and its keychain entry are already gone when this is known.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Revocation {
    /// The provider is being asked to revoke it: `Effect::Revoke` with this ticket does it.
    /// The ticket is a number, not the token: the saved sign-in stays inside the backend.
    Ask(u64),
    /// Already known, with nothing to ask.
    Settled(RevokeResult),
}

/// How it ended, for each of the plain sentences the panel can say.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevokeResult {
    /// The provider revoked it.
    Revoked,
    /// The provider has no way to revoke it from here.
    NotOffered,
    /// GitHub: only the user can revoke it, on github.com.
    GithubManual,
    /// The provider did not answer in time or could not be reached.
    NoAnswer,
    /// Removed from this computer only: the provider refused, or Nexus had no saved
    /// sign-in to send.
    OnlyHere,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuditFilter {
    All,
    Allowed,
    Blocked,
}

impl AuditFilter {
    pub fn matches(self, verdict: Verdict) -> bool {
        match self {
            AuditFilter::All => true,
            AuditFilter::Allowed => verdict == Verdict::Allow,
            AuditFilter::Blocked => verdict == Verdict::Block,
        }
    }
}

/// What the sign-in needs the user to see, once it has started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttemptInfo {
    Browser {
        url: Hidden,
    },
    Device {
        user_code: Hidden,
        verification_uri: String,
        expires_in_secs: u64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    Cancelled,
    TimedOut,
    Other,
}

/// Why a sign-in ended without an account. The text is written for the user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignInFailure {
    pub kind: FailureKind,
    pub message: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResetReport {
    pub accounts_removed: usize,
}

/// What the login-service buttons can ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceAction {
    /// Register the login service and start the server.
    SetUp,
    Start,
    Stop,
    /// Take the server out of the login (and stop it).
    Remove,
    /// Register again so the service runs this copy of Nexus.
    Update,
}

/// How a service action ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceReport {
    pub state: ServiceState,
    /// The server answered `/healthz` when the action finished.
    pub server_up: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeKind {
    Added,
    Updated,
    Replaced,
    Removed,
    Unchanged,
}

/// Where an update check stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking,
    Done(UpdateCheck),
    Failed(String),
}

/// What connecting or disconnecting one agent did. Holds no secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentChange {
    pub kind: ChangeKind,
    pub file: String,
    pub backup: Option<String>,
    pub project_entries: usize,
    pub project_folders: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AgentFailure {
    /// A `nexus` entry that points elsewhere is there; replacing it needs a yes.
    NeedsReplace {
        what: String,
    },
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentReport {
    pub agent: AgentId,
    pub result: Result<AgentChange, AgentFailure>,
}

#[derive(Debug, Clone)]
pub enum Msg {
    Navigate(Screen),
    Escape,
    /// Reload what the current screen shows.
    Refresh,
    /// A second has passed (only while a sign-in is waiting).
    Tick,
    PollServer,
    DismissNotice,
    /// Something that ran in the background failed in a way the user should hear about.
    LinkFailed(String),

    AccountsLoaded(Result<Vec<Account>, String>),
    AuditLoaded(Vec<AuditEntry>),
    ServerLoaded(ServerStatus),
    AgentsLoaded(Vec<DetectedAgent>),
    ServiceLoaded(ServiceState),
    CheckUpdates,
    UpdatesChecked(Result<UpdateCheck, String>),
    /// Open the page of the newer version that was found.
    OpenReleasePage,
    /// A login-service button.
    ServiceDo(ServiceAction),
    ServiceDone {
        action: ServiceAction,
        result: Result<ServiceReport, String>,
    },

    ServicesLoaded(ServicesLoaded),
    /// Open the "Add a service" form.
    OpenAddService,
    ServiceNameInput(String),
    ServiceUrlInput(String),
    AddServiceSubmit,
    /// The new service, or why it was refused.
    ServiceAdded(Result<ServiceInfo, String>),
    /// Remove a service the user added. With accounts it asks first.
    AskRemoveService(String),
    ConfirmRemoveService,
    ServiceRemoved {
        id: String,
        name: String,
        result: ServiceRemoval,
    },

    ServiceSearch(String),
    SelectService(String),
    /// `existing` is the label of an account to sign in to again.
    OpenAdd {
        service_id: String,
        existing: Option<String>,
    },
    AddLabel(String),
    AddSubmit,
    CancelSignIn,
    CloseDialog,
    SignInBegun {
        req: u64,
        result: Result<AttemptInfo, String>,
    },
    SignInFinished {
        req: u64,
        result: Result<Account, SignInFailure>,
    },
    CopyLink,
    CopyCode,
    OpenLinkAgain,

    ToggleMode {
        service: String,
        label: String,
    },
    ModeChanged {
        service: String,
        label: String,
        mode: Mode,
        result: Result<(), String>,
    },
    AskRemove {
        service: String,
        label: String,
    },
    ConfirmRemove,
    Removed {
        service: String,
        label: String,
        result: Result<Revocation, String>,
    },
    /// What each provider said when asked to revoke the accounts just removed.
    Revoked {
        service_name: String,
        results: Vec<(String, RevokeResult)>,
    },
    OpenNoticeLink,

    SetAuditFilter(AuditFilter),
    AuditSearch(String),
    SelectAudit(Option<usize>),

    ShowConnect(Option<AgentId>),
    /// Open or close the list of projects that have their own `nexus` entry (Agents screen).
    ToggleOverrides(AgentId),
    CopySnippet(AgentId),
    CopyToken,
    /// Write Nexus into the agent's settings.
    ConnectAgent(AgentId),
    /// The user said yes to replacing a `nexus` entry that points elsewhere.
    ConfirmReplace,
    /// Take Nexus out of the agent's settings.
    DisconnectAgent(AgentId),
    AgentsChanged(Vec<AgentReport>),

    SetTheme(ThemePref),
    CopyConfigPath,
    AskReset,
    ConfirmReset,
    ResetDone(Result<ResetReport, String>),

    FirstRunToggleAgent(AgentId),
    FirstRunFinish,
}

/// Something for the shell to do. Results come back as messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    LoadAccounts,
    LoadServices,
    AddService {
        name: String,
        url: String,
    },
    RemoveService {
        id: String,
    },
    LoadAudit,
    LoadServer,
    LoadAgents,
    LoadService,
    Service(ServiceAction),
    /// Ask the release channel whether a newer Nexus exists. Check only: nothing is
    /// downloaded.
    CheckUpdates,
    /// Write Nexus into these agents' settings. `replace` says whether an entry named
    /// `nexus` that points elsewhere may be replaced. The backend reads the access token
    /// itself: it is never in a message.
    ConnectAgents {
        agents: Vec<AgentId>,
        replace: bool,
    },
    DisconnectAgent(AgentId),
    SetMode {
        service: String,
        label: String,
        mode: Mode,
    },
    RemoveAccount {
        service: String,
        label: String,
    },
    /// Ask the provider to revoke the sign-ins of accounts that are already removed, and
    /// answer for every account (those already settled come back as they are). A ticket
    /// names one saved sign-in the backend is holding; none holds a token.
    Revoke {
        service_name: String,
        accounts: Vec<(String, Revocation)>,
    },
    BeginSignIn {
        req: u64,
        service: String,
        label: String,
        existing: bool,
    },
    WaitSignIn {
        req: u64,
        label: String,
        existing: bool,
        deadline_secs: u64,
    },
    CancelSignIn {
        req: u64,
    },
    OpenUrl(Hidden),
    /// Put this on the clipboard. Handled by the window shell.
    Copy(Hidden),
    SavePrefs(Prefs),
    Reset,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeKind {
    Info,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub kind: NoticeKind,
    pub text: String,
    /// A page to open for what the text says, with the button's words.
    pub link: Option<NoticeLink>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeLink {
    pub label: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Flow {
    Browser { url: Hidden },
    Device { user_code: Hidden, uri: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddPhase {
    /// Asking for the account's name.
    Form,
    /// Finding the service's sign-in page (no link yet).
    Starting { req: u64 },
    /// Waiting for the user at the provider.
    Waiting { req: u64, flow: Flow, deadline: u64 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddDialog {
    pub service_id: String,
    pub label: String,
    /// Signing in again to an account that exists: its name cannot change.
    pub existing: bool,
    pub error: Option<String>,
    pub phase: AddPhase,
}

/// The "Add a service" form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddServiceDialog {
    pub name: String,
    pub url: String,
    pub error: Option<String>,
    /// Submitted and waiting for the answer.
    pub busy: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dialog {
    Add(AddDialog),
    AddService(AddServiceDialog),
    ConfirmRemoveService {
        id: String,
        name: String,
        accounts: usize,
    },
    ConfirmRemove {
        service: String,
        service_name: String,
        label: String,
    },
    ConfirmReset,
    /// An entry named `nexus` that points elsewhere is in the agent's settings.
    ConfirmReplace {
        agent: AgentId,
        what: String,
        file: String,
    },
}

pub struct Model {
    pub screen: Screen,
    pub prefs: Prefs,
    pub config_dir: String,
    pub services: Vec<ServiceInfo>,
    /// Why the services the user added are not in the list (a damaged file).
    pub services_problem: Option<String>,
    pub accounts: Vec<Account>,
    pub accounts_error: Option<String>,
    pub service_search: String,
    pub selected_service: Option<String>,
    pub dialog: Option<Dialog>,
    pub notice: Option<Notice>,
    /// Oldest first, as read.
    pub audit: Vec<AuditEntry>,
    pub audit_filter: AuditFilter,
    pub audit_search: String,
    pub selected_audit: Option<usize>,
    pub server: ServerStatus,
    pub agents: Vec<DetectedAgent>,
    /// The login service, once asked. `None` until the first answer.
    pub service: Option<ServiceState>,
    /// A service action that has been asked for and has not finished.
    pub service_busy: Option<ServiceAction>,
    /// What the Settings "Updates" card shows. Nothing is checked until the user asks.
    pub updates: UpdateState,
    pub connect_agent: Option<AgentId>,
    /// The agents whose "projects use their own nexus entry" list is open.
    pub overrides_open: BTreeSet<AgentId>,
    pub first_run_agents: BTreeSet<AgentId>,
    next_req: u64,
    sign_in_req: Option<u64>,
    accounts_seen: bool,
}

impl Model {
    pub fn new(config_dir: String, services: Vec<ServiceInfo>, prefs: Prefs) -> Model {
        let screen = if prefs.first_run_done {
            Screen::Services
        } else {
            Screen::FirstRun
        };
        let selected_service = services.first().map(|s| s.id.clone());
        Model {
            screen,
            prefs,
            config_dir,
            services,
            services_problem: None,
            accounts: Vec::new(),
            accounts_error: None,
            service_search: String::new(),
            selected_service,
            dialog: None,
            notice: None,
            audit: Vec::new(),
            audit_filter: AuditFilter::All,
            audit_search: String::new(),
            selected_audit: None,
            server: ServerStatus::Unknown,
            agents: Vec::new(),
            service: None,
            service_busy: None,
            updates: UpdateState::Idle,
            connect_agent: None,
            overrides_open: BTreeSet::new(),
            first_run_agents: BTreeSet::new(),
            next_req: 1,
            sign_in_req: None,
            accounts_seen: false,
        }
    }

    /// What to load when the window opens.
    pub fn startup_effects() -> Vec<Effect> {
        vec![
            Effect::LoadServices,
            Effect::LoadAccounts,
            Effect::LoadAudit,
            Effect::LoadServer,
            Effect::LoadAgents,
            Effect::LoadService,
        ]
    }

    pub fn service(&self, id: &str) -> Option<&ServiceInfo> {
        self.services.iter().find(|s| s.id == id)
    }

    pub fn service_name(&self, id: &str) -> String {
        self.service(id)
            .map_or_else(|| id.to_string(), |s| s.name.clone())
    }

    pub fn accounts_of<'a>(&'a self, service: &'a str) -> impl Iterator<Item = &'a Account> + 'a {
        self.accounts.iter().filter(move |a| a.service == service)
    }

    pub fn add_dialog(&self) -> Option<&AddDialog> {
        match &self.dialog {
            Some(Dialog::Add(add)) => Some(add),
            _ => None,
        }
    }

    /// True while a sign-in is waiting, so the shell runs its one-second clock.
    pub fn is_waiting(&self) -> bool {
        matches!(
            self.add_dialog().map(|a| &a.phase),
            Some(AddPhase::Waiting { .. })
        )
    }

    /// Seconds left before the sign-in gives up, if one is waiting.
    pub fn seconds_left(&self, now: u64) -> Option<u64> {
        match self.add_dialog().map(|a| &a.phase) {
            Some(AddPhase::Waiting { deadline, .. }) => Some(deadline.saturating_sub(now)),
            _ => None,
        }
    }

    fn info(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice {
            kind: NoticeKind::Info,
            text: text.into(),
            link: None,
        });
    }

    fn error(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice {
            kind: NoticeKind::Error,
            text: text.into(),
            link: None,
        });
    }

    fn reload_for(&self, screen: Screen) -> Vec<Effect> {
        match screen {
            Screen::Services => vec![Effect::LoadServices, Effect::LoadAccounts],
            Screen::Activity => vec![Effect::LoadAudit],
            Screen::Agents => vec![
                Effect::LoadServer,
                Effect::LoadService,
                Effect::LoadAgents,
                Effect::LoadAudit,
            ],
            Screen::FirstRun => vec![
                Effect::LoadServices,
                Effect::LoadServer,
                Effect::LoadService,
                Effect::LoadAgents,
                Effect::LoadAccounts,
            ],
            Screen::Settings => vec![Effect::LoadService],
        }
    }
}

/// The label must be something an agent can say: not empty, one line, not long.
/// The detail panel must show a service that is in the list: if the selected one is not
/// (nothing selected yet, or the search filtered it out), take the top row.
fn keep_selection_visible(model: &mut Model) {
    let visible = crate::viewmodel::visible_services(model);
    let selected_is_listed = model
        .selected_service
        .as_deref()
        .is_some_and(|id| visible.iter().any(|s| s.id == id));
    if !selected_is_listed && let Some(first) = visible.first() {
        model.selected_service = Some(first.id.clone());
    }
}

pub fn check_label(label: &str) -> Result<String, String> {
    let label = label.trim();
    if label.is_empty() {
        return Err("Give this account a name, for example Work or Personal.".to_string());
    }
    if label.chars().count() > MAX_LABEL_CHARS {
        return Err(format!("Keep the name under {MAX_LABEL_CHARS} characters."));
    }
    if label.chars().any(char::is_control) {
        return Err("The name cannot contain line breaks or control characters.".to_string());
    }
    Ok(label.to_string())
}

fn same_label(a: &str, b: &str) -> bool {
    a.trim().to_lowercase() == b.trim().to_lowercase()
}

/// Apply one message. `now` is the clock in unix seconds.
pub fn update(model: &mut Model, msg: Msg, now: u64) -> Vec<Effect> {
    match msg {
        Msg::Navigate(screen) => {
            if matches!(model.dialog, Some(Dialog::Add(_))) {
                return Vec::new(); // finish or cancel the sign-in first
            }
            model.screen = screen;
            model.dialog = None;
            model.notice = None;
            model.connect_agent = None;
            model.overrides_open.clear();
            model.reload_for(screen)
        }
        Msg::Escape => escape(model),
        Msg::Refresh => {
            let screen = model.screen;
            model.reload_for(screen)
        }
        Msg::Tick => tick(model, now),
        Msg::PollServer => {
            if matches!(model.screen, Screen::Agents | Screen::FirstRun) {
                vec![Effect::LoadServer, Effect::LoadService]
            } else {
                Vec::new()
            }
        }
        Msg::DismissNotice => {
            model.notice = None;
            Vec::new()
        }
        Msg::LinkFailed(message) => {
            model.error(message);
            Vec::new()
        }

        Msg::AccountsLoaded(result) => {
            let first_load = !model.accounts_seen;
            model.accounts_seen = true;
            match result {
                Ok(accounts) => {
                    model.accounts = accounts;
                    model.accounts_error = None;
                    if first_load {
                        // The list puts services with accounts first; start on the top one.
                        model.selected_service = None;
                    }
                    keep_selection_visible(model);
                    // Someone who already has accounts does not need the welcome screen.
                    if first_load
                        && !model.prefs.first_run_done
                        && !model.accounts.is_empty()
                        && model.screen == Screen::FirstRun
                    {
                        model.prefs.first_run_done = true;
                        model.screen = Screen::Services;
                        return vec![Effect::SavePrefs(model.prefs.clone())];
                    }
                }
                Err(message) => model.accounts_error = Some(message),
            }
            Vec::new()
        }
        Msg::AuditLoaded(entries) => {
            let skip = entries.len().saturating_sub(AUDIT_LIMIT);
            model.audit = entries.into_iter().skip(skip).collect();
            model.selected_audit = None;
            Vec::new()
        }
        Msg::ServerLoaded(status) => {
            model.server = status;
            Vec::new()
        }
        Msg::AgentsLoaded(agents) => {
            model.agents = agents;
            Vec::new()
        }

        Msg::ServicesLoaded(loaded) => {
            model.services = loaded.services;
            model.services_problem = loaded.problem;
            keep_selection_visible(model);
            Vec::new()
        }
        Msg::OpenAddService => {
            if model.dialog.is_none() {
                model.dialog = Some(Dialog::AddService(AddServiceDialog {
                    name: String::new(),
                    url: String::new(),
                    error: None,
                    busy: false,
                }));
            }
            Vec::new()
        }
        Msg::ServiceNameInput(text) => {
            if let Some(Dialog::AddService(form)) = &mut model.dialog
                && !form.busy
            {
                form.name = text;
                form.error = None;
            }
            Vec::new()
        }
        Msg::ServiceUrlInput(text) => {
            if let Some(Dialog::AddService(form)) = &mut model.dialog
                && !form.busy
            {
                form.url = text;
                form.error = None;
            }
            Vec::new()
        }
        Msg::AddServiceSubmit => add_service_submit(model),
        Msg::ServiceAdded(result) => service_added(model, result),
        Msg::AskRemoveService(id) => ask_remove_service(model, id),
        Msg::ConfirmRemoveService => {
            if let Some(Dialog::ConfirmRemoveService { id, .. }) = model.dialog.take() {
                return vec![Effect::RemoveService { id }];
            }
            Vec::new()
        }
        Msg::ServiceRemoved { id, name, result } => service_removed(model, id, name, result),

        Msg::ServiceSearch(text) => {
            model.service_search = text;
            keep_selection_visible(model);
            Vec::new()
        }
        Msg::SelectService(id) => {
            if model.service(&id).is_some() {
                model.selected_service = Some(id);
            }
            Vec::new()
        }
        Msg::OpenAdd {
            service_id,
            existing,
        } => open_add(model, service_id, existing),
        Msg::AddLabel(text) => {
            if let Some(Dialog::Add(add)) = &mut model.dialog
                && matches!(add.phase, AddPhase::Form)
                && !add.existing
            {
                add.label = text;
                add.error = None;
            }
            Vec::new()
        }
        Msg::AddSubmit => add_submit(model),
        Msg::CancelSignIn => cancel_sign_in(model),
        Msg::CloseDialog => close_dialog(model),
        Msg::SignInBegun { req, result } => sign_in_begun(model, req, result, now),
        Msg::SignInFinished { req, result } => sign_in_finished(model, req, result),
        Msg::CopyLink => {
            if let Some(AddPhase::Waiting {
                flow: Flow::Browser { url },
                ..
            }) = model.add_dialog().map(|a| a.phase.clone())
            {
                model.info("Sign-in link copied. Paste it into a browser.");
                return vec![Effect::Copy(url)];
            }
            Vec::new()
        }
        Msg::CopyCode => {
            if let Some(AddPhase::Waiting {
                flow: Flow::Device { user_code, .. },
                ..
            }) = model.add_dialog().map(|a| a.phase.clone())
            {
                model.info("Code copied.");
                return vec![Effect::Copy(user_code)];
            }
            Vec::new()
        }
        Msg::OpenLinkAgain => match model.add_dialog().map(|a| a.phase.clone()) {
            Some(AddPhase::Waiting {
                flow: Flow::Browser { url },
                ..
            }) => vec![Effect::OpenUrl(url)],
            Some(AddPhase::Waiting {
                flow: Flow::Device { uri, .. },
                ..
            }) => vec![Effect::OpenUrl(Hidden::new(uri))],
            _ => Vec::new(),
        },

        Msg::ToggleMode { service, label } => {
            let Some(account) = model
                .accounts
                .iter()
                .find(|a| a.service == service && same_label(&a.label, &label))
            else {
                return Vec::new();
            };
            let mode = match account.mode {
                Mode::ReadOnly => Mode::SafeWrites,
                Mode::SafeWrites => Mode::ReadOnly,
            };
            vec![Effect::SetMode {
                service,
                label: account.label.clone(),
                mode,
            }]
        }
        Msg::ModeChanged {
            service,
            label,
            mode,
            result,
        } => match result {
            Ok(()) => {
                if let Some(account) = model
                    .accounts
                    .iter_mut()
                    .find(|a| a.service == service && same_label(&a.label, &label))
                {
                    account.mode = mode;
                }
                Vec::new()
            }
            Err(message) => {
                model.error(format!("Could not change the mode: {message}"));
                vec![Effect::LoadAccounts]
            }
        },
        Msg::AskRemove { service, label } => {
            if model.dialog.is_some() {
                return Vec::new();
            }
            model.dialog = Some(Dialog::ConfirmRemove {
                service_name: model.service_name(&service),
                service,
                label,
            });
            Vec::new()
        }
        Msg::ConfirmRemove => {
            if let Some(Dialog::ConfirmRemove { service, label, .. }) = model.dialog.take() {
                return vec![Effect::RemoveAccount { service, label }];
            }
            Vec::new()
        }
        Msg::Removed {
            service,
            label,
            result,
        } => match result {
            Ok(revocation) => {
                model
                    .accounts
                    .retain(|a| !(a.service == service && same_label(&a.label, &label)));
                let service_name = model.service_name(&service);
                match revocation {
                    Revocation::Ask(ticket) => {
                        model.info(format!(
                            "Removed {label}. Its saved sign-in was deleted from the system keychain. Asking {service_name} to revoke it too…"
                        ));
                        vec![Effect::Revoke {
                            service_name,
                            accounts: vec![(label, Revocation::Ask(ticket))],
                        }]
                    }
                    Revocation::Settled(result) => {
                        model.notice = Some(revoked_notice(&service_name, &[(label, result)]));
                        Vec::new()
                    }
                }
            }
            Err(message) => {
                model.error(format!("Could not remove {label}: {message}"));
                vec![Effect::LoadAccounts]
            }
        },

        Msg::Revoked {
            service_name,
            results,
        } => {
            apply_revocation(model, &service_name, &results);
            Vec::new()
        }
        Msg::OpenNoticeLink => match model.notice.as_ref().and_then(|n| n.link.as_ref()) {
            Some(link) => vec![Effect::OpenUrl(Hidden::new(link.url.clone()))],
            None => Vec::new(),
        },

        Msg::SetAuditFilter(filter) => {
            model.audit_filter = filter;
            model.selected_audit = None;
            Vec::new()
        }
        Msg::AuditSearch(text) => {
            model.audit_search = text;
            model.selected_audit = None;
            Vec::new()
        }
        Msg::SelectAudit(index) => {
            model.selected_audit = index.filter(|i| *i < model.audit.len());
            Vec::new()
        }

        Msg::ShowConnect(agent) => {
            model.connect_agent = agent;
            Vec::new()
        }
        Msg::ToggleOverrides(agent) => {
            if !model.overrides_open.remove(&agent) {
                model.overrides_open.insert(agent);
            }
            Vec::new()
        }
        Msg::CopySnippet(agent) => {
            let (Some(url), Some(token)) = (model.server.url(), model.server.token()) else {
                model.error(NO_SERVER);
                return Vec::new();
            };
            let text = snippet(agent, &url, token.expose()).body;
            model.info(format!(
                "Copied the {} settings, with the access token in them.",
                agent.name()
            ));
            vec![Effect::Copy(Hidden::new(text))]
        }
        Msg::CopyToken => match model.server.token().cloned() {
            Some(token) => {
                model.info("Access token copied.");
                vec![Effect::Copy(token)]
            }
            None => {
                model.error(NO_SERVER);
                Vec::new()
            }
        },
        Msg::CheckUpdates => {
            if model.updates == UpdateState::Checking {
                return Vec::new();
            }
            model.updates = UpdateState::Checking;
            vec![Effect::CheckUpdates]
        }
        Msg::UpdatesChecked(result) => {
            model.updates = match result {
                Ok(found) => UpdateState::Done(found),
                Err(message) => UpdateState::Failed(message),
            };
            Vec::new()
        }
        Msg::OpenReleasePage => match &model.updates {
            UpdateState::Done(UpdateCheck::Available(release)) => {
                vec![Effect::OpenUrl(Hidden::new(release.page.clone()))]
            }
            _ => Vec::new(),
        },
        Msg::ServiceLoaded(state) => {
            model.service = Some(state);
            Vec::new()
        }
        Msg::ServiceDo(action) => {
            if model.service_busy.is_some() {
                return Vec::new();
            }
            model.service_busy = Some(action);
            vec![Effect::Service(action)]
        }
        Msg::ServiceDone { action, result } => {
            model.service_busy = None;
            match result {
                Ok(report) => {
                    model.service = Some(report.state.clone());
                    model.info(service_done_text(action, &report));
                    vec![Effect::LoadServer, Effect::LoadAgents]
                }
                Err(message) => {
                    model.error(message);
                    vec![Effect::LoadService, Effect::LoadServer]
                }
            }
        }
        Msg::ConnectAgent(agent) => {
            if model.server.url().is_none() {
                model.error(NO_SERVER);
                return Vec::new();
            }
            let connection = model
                .agents
                .iter()
                .find(|a| a.id == agent)
                .map(|a| a.connection.clone());
            match connection.map(|c| (c.state.clone(), c.file)) {
                Some((ConnState::Elsewhere { what }, file)) => {
                    model.dialog = Some(Dialog::ConfirmReplace { agent, what, file });
                    Vec::new()
                }
                Some((ConnState::CannotEdit { why }, _)) => {
                    model.error(why);
                    Vec::new()
                }
                _ => vec![Effect::ConnectAgents {
                    agents: vec![agent],
                    replace: false,
                }],
            }
        }
        Msg::ConfirmReplace => {
            if let Some(Dialog::ConfirmReplace { agent, .. }) = &model.dialog {
                let agent = *agent;
                model.dialog = None;
                return vec![Effect::ConnectAgents {
                    agents: vec![agent],
                    replace: true,
                }];
            }
            Vec::new()
        }
        Msg::DisconnectAgent(agent) => vec![Effect::DisconnectAgent(agent)],
        Msg::AgentsChanged(reports) => {
            model.notice = Some(agents_notice(&reports));
            vec![Effect::LoadAgents]
        }

        Msg::SetTheme(theme) => {
            model.prefs.theme = theme;
            vec![Effect::SavePrefs(model.prefs.clone())]
        }
        Msg::CopyConfigPath => {
            model.info("Folder path copied.");
            vec![Effect::Copy(Hidden::new(model.config_dir.clone()))]
        }
        Msg::AskReset => {
            if model.dialog.is_none() {
                model.dialog = Some(Dialog::ConfirmReset);
            }
            Vec::new()
        }
        Msg::ConfirmReset => {
            if matches!(model.dialog, Some(Dialog::ConfirmReset)) {
                model.dialog = None;
                return vec![Effect::Reset];
            }
            Vec::new()
        }
        Msg::ResetDone(result) => match result {
            Ok(report) => {
                model.accounts.clear();
                model.audit.clear();
                model.selected_audit = None;
                model.prefs = Prefs::default();
                model.screen = Screen::FirstRun;
                model.info(format!(
                    "Nexus was reset: {} account{} removed.",
                    report.accounts_removed,
                    if report.accounts_removed == 1 {
                        ""
                    } else {
                        "s"
                    }
                ));
                vec![
                    Effect::LoadServices,
                    Effect::LoadAccounts,
                    Effect::LoadServer,
                ]
            }
            Err(message) => {
                model.error(format!("Reset stopped: {message}"));
                vec![Effect::LoadAccounts, Effect::LoadAudit]
            }
        },

        Msg::FirstRunToggleAgent(agent) => {
            if !model.first_run_agents.remove(&agent) {
                model.first_run_agents.insert(agent);
            }
            Vec::new()
        }
        Msg::FirstRunFinish => {
            model.prefs.first_run_done = true;
            model.screen = Screen::Services;
            let mut effects = vec![Effect::SavePrefs(model.prefs.clone()), Effect::LoadAccounts];
            let ticked: Vec<AgentId> = std::mem::take(&mut model.first_run_agents)
                .into_iter()
                .collect();
            if !ticked.is_empty() {
                if model.server.url().is_some() {
                    effects.push(Effect::ConnectAgents {
                        agents: ticked,
                        replace: false,
                    });
                } else {
                    model.info(
                        "The agents you ticked were not connected, because the Nexus server is not set up yet. Open Agents to set it up and connect them.",
                    );
                }
            }
            effects
        }
    }
}

fn escape(model: &mut Model) -> Vec<Effect> {
    if model.dialog.is_some() {
        return close_dialog(model);
    }
    if model.connect_agent.take().is_some() {
        return Vec::new();
    }
    if model.selected_audit.take().is_some() {
        return Vec::new();
    }
    model.notice = None;
    Vec::new()
}

fn close_dialog(model: &mut Model) -> Vec<Effect> {
    if matches!(model.dialog, Some(Dialog::Add(_))) {
        return cancel_sign_in(model);
    }
    if matches!(&model.dialog, Some(Dialog::AddService(form)) if form.busy) {
        return Vec::new(); // the answer is on its way
    }
    model.dialog = None;
    Vec::new()
}

fn tick(model: &mut Model, now: u64) -> Vec<Effect> {
    let Some(Dialog::Add(add)) = &mut model.dialog else {
        return Vec::new();
    };
    let AddPhase::Waiting { req, deadline, .. } = add.phase else {
        return Vec::new();
    };
    if now < deadline + DEADLINE_GRACE_SECS {
        return Vec::new();
    }
    add.phase = AddPhase::Form;
    add.error = Some(timed_out_text());
    model.sign_in_req = None;
    vec![Effect::CancelSignIn { req }]
}

fn timed_out_text() -> String {
    "The sign-in took too long. Start again.".to_string()
}

fn add_service_submit(model: &mut Model) -> Vec<Effect> {
    let Some(Dialog::AddService(form)) = &mut model.dialog else {
        return Vec::new();
    };
    if form.busy {
        return Vec::new();
    }
    let (name, url) = (form.name.trim().to_string(), form.url.trim().to_string());
    if name.is_empty() {
        form.error = Some("Give the service a name, for example Acme Tools.".to_string());
        return Vec::new();
    }
    if url.is_empty() {
        form.error = Some(
            "Enter the service's MCP address, for example https://mcp.example.com/mcp.".to_string(),
        );
        return Vec::new();
    }
    form.busy = true;
    form.error = None;
    vec![Effect::AddService { name, url }]
}

fn service_added(model: &mut Model, result: Result<ServiceInfo, String>) -> Vec<Effect> {
    match result {
        Ok(info) => {
            let name = info.name.clone();
            if matches!(model.dialog, Some(Dialog::AddService(_))) {
                model.dialog = None;
            }
            model.services.retain(|s| s.id != info.id);
            model.selected_service = Some(info.id.clone());
            model.services.push(info);
            model.service_search.clear();
            model.info(format!(
                "Added {name}. Add an account to start using it; agents may call it only as read-only until you switch an account to safe writes."
            ));
            vec![Effect::LoadServices]
        }
        Err(message) => {
            if let Some(Dialog::AddService(form)) = &mut model.dialog {
                form.busy = false;
                form.error = Some(message);
            } else {
                model.error(message);
            }
            Vec::new()
        }
    }
}

fn ask_remove_service(model: &mut Model, id: String) -> Vec<Effect> {
    if model.dialog.is_some() {
        return Vec::new();
    }
    let Some(service) = model.service(&id).filter(|s| s.custom) else {
        return Vec::new();
    };
    let name = service.name.clone();
    let accounts = model.accounts_of(&id).count();
    if accounts == 0 {
        return vec![Effect::RemoveService { id }];
    }
    model.dialog = Some(Dialog::ConfirmRemoveService { id, name, accounts });
    Vec::new()
}

fn service_removed(
    model: &mut Model,
    id: String,
    name: String,
    result: ServiceRemoval,
) -> Vec<Effect> {
    let result_revocations = result.revocations.clone();
    let accounts = result.removed_accounts.len();
    model.accounts.retain(|a| {
        !(a.service == id
            && result
                .removed_accounts
                .iter()
                .any(|l| same_label(&a.label, l)))
    });
    let plural = if accounts == 1 { "" } else { "s" };
    if result.entry_removed {
        model.services.retain(|s| s.id != id);
        keep_selection_visible(model);
        model.info(if accounts == 0 {
            format!("Removed {name}.")
        } else {
            format!(
                "Removed {name} and its {accounts} account{plural}. Their saved sign-ins were deleted from the system keychain."
            )
        });
    } else {
        let why = result
            .error
            .unwrap_or_else(|| "Something went wrong.".to_string());
        model.error(if accounts == 0 {
            format!("Could not remove {name}: {why} {name} is still listed, so you can try again.")
        } else {
            format!(
                "Could not remove {name}: {why} {accounts} account{plural} had already been removed; {name} is still listed, so you can try again."
            )
        });
    }
    let mut effects = vec![Effect::LoadServices, Effect::LoadAccounts];
    if result_revocations
        .iter()
        .any(|(_, r)| matches!(r, Revocation::Ask(_)))
    {
        // Every account goes along, the settled ones too, so the final notice names them all.
        effects.push(Effect::Revoke {
            service_name: name,
            accounts: result_revocations,
        });
    } else if !result_revocations.is_empty() {
        let settled: Vec<(String, RevokeResult)> = result_revocations
            .into_iter()
            .filter_map(|(label, r)| match r {
                Revocation::Settled(result) => Some((label, result)),
                Revocation::Ask(_) => None,
            })
            .collect();
        apply_revocation(model, &name, &settled);
    }
    effects
}

/// Show what the providers said. When an error is on screen (a service that could not be
/// removed completely) the words go after it, so the error is never replaced by good news.
fn apply_revocation(model: &mut Model, service_name: &str, results: &[(String, RevokeResult)]) {
    let fresh = revoked_notice(service_name, results);
    match model.notice.as_mut() {
        Some(shown) if shown.kind == NoticeKind::Error => {
            shown.text.push(' ');
            shown.text.push_str(&fresh.text);
            if fresh.link.is_some() {
                shown.link = fresh.link;
            }
        }
        _ => model.notice = Some(fresh),
    }
}

/// What became of one account's sign-in at its provider, as the end of a sentence.
fn account_phrase(service_name: &str, result: RevokeResult) -> String {
    match result {
        RevokeResult::Revoked => format!("{service_name} revoked it too"),
        RevokeResult::NotOffered => format!(
            "{service_name} has no way to revoke it from here, so it may still be valid there"
        ),
        RevokeResult::GithubManual => format!(
            "revoke it at GitHub by hand, under Authorized GitHub Apps ({GITHUB_AUTHORIZED_APPS})"
        ),
        RevokeResult::NoAnswer => {
            format!("{service_name} did not answer in time, so it may still be valid there")
        }
        RevokeResult::OnlyHere => format!(
            "removed from this computer only; {service_name} could not revoke it, so it may still be valid there"
        ),
    }
}

/// The one plain notice for what the providers said about the accounts just removed.
/// Removing never failed here: every account is already gone from this computer, and the
/// words say what is left to do, if anything.
fn revoked_notice(service_name: &str, results: &[(String, RevokeResult)]) -> Notice {
    let mut link = None;
    let text = match results {
        [] => format!("Removed from this computer. Nothing was left to revoke at {service_name}."),
        [(label, result)] => match result {
            RevokeResult::Revoked => format!(
                "Removed {label}. Its saved sign-in was deleted from the system keychain, and {service_name} revoked it too."
            ),
            RevokeResult::NotOffered => format!(
                "Removed {label} from this computer. {service_name} has no way to revoke it from here, so the sign-in may still be valid there."
            ),
            RevokeResult::GithubManual => {
                link = Some(NoticeLink {
                    label: "Open GitHub".to_string(),
                    url: GITHUB_AUTHORIZED_APPS.to_string(),
                });
                format!(
                    "Removed {label} from this computer. To revoke it at GitHub too, open Authorized GitHub Apps ({GITHUB_AUTHORIZED_APPS}) and revoke Nexus."
                )
            }
            RevokeResult::NoAnswer => format!(
                "Removed {label} from this computer. {service_name} did not answer in time, so the sign-in may still be valid there."
            ),
            RevokeResult::OnlyHere => format!(
                "Removed {label} from this computer only. {service_name} could not revoke it, so the sign-in may still be valid there."
            ),
        },
        many => {
            let revoked = many
                .iter()
                .filter(|(_, r)| *r == RevokeResult::Revoked)
                .count();
            let total = many.len();
            if many.iter().any(|(_, r)| *r == RevokeResult::GithubManual) {
                link = Some(NoticeLink {
                    label: "Open GitHub".to_string(),
                    url: GITHUB_AUTHORIZED_APPS.to_string(),
                });
            }
            if revoked == total {
                format!(
                    "Removed {total} accounts from this computer. {service_name} revoked all of their sign-ins too."
                )
            } else {
                // Each account by name, so none is lost in a count.
                let each = many
                    .iter()
                    .map(|(label, result)| {
                        format!("{label}: {}.", account_phrase(service_name, *result))
                    })
                    .collect::<Vec<_>>()
                    .join(" ");
                format!("Removed {total} accounts from this computer. {each}")
            }
        }
    };
    Notice {
        kind: NoticeKind::Info,
        text,
        link,
    }
}

fn open_add(model: &mut Model, service_id: String, existing: Option<String>) -> Vec<Effect> {
    if model.dialog.is_some() {
        return Vec::new();
    }
    let Some(service) = model.service(&service_id) else {
        return Vec::new();
    };
    if let Some(reason) = &service.unavailable {
        let reason = reason.clone();
        model.error(reason);
        return Vec::new();
    }
    let is_existing = existing.is_some();
    model.dialog = Some(Dialog::Add(AddDialog {
        service_id,
        label: existing.unwrap_or_default(),
        existing: is_existing,
        error: None,
        phase: AddPhase::Form,
    }));
    Vec::new()
}

fn add_submit(model: &mut Model) -> Vec<Effect> {
    let Some(Dialog::Add(add)) = &model.dialog else {
        return Vec::new();
    };
    if !matches!(add.phase, AddPhase::Form) {
        return Vec::new();
    }
    let service_id = add.service_id.clone();
    let existing = add.existing;
    let checked = check_label(&add.label).and_then(|label| {
        let taken = model
            .accounts
            .iter()
            .any(|a| a.service == service_id && same_label(&a.label, &label));
        if existing || !taken {
            Ok(label)
        } else {
            Err(format!(
                "You already have a {} account called {label}. Pick another name.",
                model.service_name(&service_id)
            ))
        }
    });
    let label = match checked {
        Ok(label) => label,
        Err(message) => {
            if let Some(Dialog::Add(add)) = &mut model.dialog {
                add.error = Some(message);
            }
            return Vec::new();
        }
    };
    let req = model.next_req;
    model.next_req += 1;
    model.sign_in_req = Some(req);
    if let Some(Dialog::Add(add)) = &mut model.dialog {
        add.label = label.clone();
        add.error = None;
        add.phase = AddPhase::Starting { req };
    }
    vec![Effect::BeginSignIn {
        req,
        service: service_id,
        label,
        existing,
    }]
}

fn cancel_sign_in(model: &mut Model) -> Vec<Effect> {
    let Some(Dialog::Add(add)) = model.dialog.take() else {
        return Vec::new();
    };
    model.sign_in_req = None;
    match add.phase {
        AddPhase::Form => Vec::new(),
        AddPhase::Starting { req } | AddPhase::Waiting { req, .. } => {
            model.info("Sign-in cancelled. Nothing was saved.");
            vec![Effect::CancelSignIn { req }]
        }
    }
}

fn sign_in_begun(
    model: &mut Model,
    req: u64,
    result: Result<AttemptInfo, String>,
    now: u64,
) -> Vec<Effect> {
    let current = matches!(
        model.add_dialog().map(|a| &a.phase),
        Some(AddPhase::Starting { req: r }) if *r == req
    );
    if !current {
        // The user cancelled while the sign-in was starting: let the backend drop it.
        return if result.is_ok() {
            vec![Effect::CancelSignIn { req }]
        } else {
            Vec::new()
        };
    }
    let (label, existing) = match model.add_dialog() {
        Some(add) => (add.label.clone(), add.existing),
        None => return Vec::new(),
    };
    let Some(Dialog::Add(add)) = &mut model.dialog else {
        return Vec::new();
    };
    match result {
        Err(message) => {
            add.phase = AddPhase::Form;
            add.error = Some(message);
            model.sign_in_req = None;
            Vec::new()
        }
        Ok(AttemptInfo::Browser { url }) => {
            add.phase = AddPhase::Waiting {
                req,
                flow: Flow::Browser { url: url.clone() },
                deadline: now + BROWSER_SIGN_IN_SECS,
            };
            vec![
                Effect::OpenUrl(url),
                Effect::WaitSignIn {
                    req,
                    label,
                    existing,
                    deadline_secs: BROWSER_SIGN_IN_SECS,
                },
            ]
        }
        Ok(AttemptInfo::Device {
            user_code,
            verification_uri,
            expires_in_secs,
        }) => {
            add.phase = AddPhase::Waiting {
                req,
                flow: Flow::Device {
                    user_code,
                    uri: verification_uri.clone(),
                },
                deadline: now + expires_in_secs,
            };
            vec![
                Effect::OpenUrl(Hidden::new(verification_uri)),
                Effect::WaitSignIn {
                    req,
                    label,
                    existing,
                    deadline_secs: expires_in_secs,
                },
            ]
        }
    }
}

fn sign_in_finished(
    model: &mut Model,
    req: u64,
    result: Result<Account, SignInFailure>,
) -> Vec<Effect> {
    let current = model.sign_in_req == Some(req);
    match result {
        Ok(account) => {
            // The account is saved whether or not the user is still looking: show it.
            if current {
                model.sign_in_req = None;
                model.dialog = None;
            }
            model.selected_service = Some(account.service.clone());
            model.info(format!(
                "Added {} to {}. New accounts start read-only.",
                account.label,
                model.service_name(&account.service)
            ));
            vec![Effect::LoadAccounts]
        }
        Err(failure) => {
            if !current {
                return Vec::new();
            }
            model.sign_in_req = None;
            match failure.kind {
                FailureKind::Cancelled => {
                    model.dialog = None;
                    model.info("Sign-in cancelled. Nothing was saved.");
                }
                FailureKind::TimedOut | FailureKind::Other => {
                    if let Some(Dialog::Add(add)) = &mut model.dialog {
                        add.phase = AddPhase::Form;
                        add.error = Some(failure.message);
                    }
                }
            }
            Vec::new()
        }
    }
}

/// The text of the snippet as shown on screen: the access token is not in it.
pub fn shown_snippet(model: &Model, agent: AgentId) -> Option<crate::agents::Snippet> {
    let url = model.server.url()?;
    Some(snippet(agent, &url, TOKEN_PLACEHOLDER))
}

fn service_done_text(action: ServiceAction, report: &ServiceReport) -> String {
    match action {
        ServiceAction::SetUp | ServiceAction::Start => {
            let lead = if action == ServiceAction::SetUp {
                "The Nexus server is set up to start when you log in"
            } else {
                "The Nexus server was started"
            };
            if report.server_up {
                format!("{lead}, and it is running.")
            } else {
                format!("{lead}. It has not answered yet; this page checks again by itself.")
            }
        }
        ServiceAction::Stop => {
            "Stopped the Nexus server. Agents cannot reach Nexus until it starts again.".to_string()
        }
        ServiceAction::Remove => {
            "Removed the Nexus server from your login. It will not start by itself next time."
                .to_string()
        }
        ServiceAction::Update => "The login service now runs this copy of Nexus.".to_string(),
    }
}

fn failure_text(failure: &AgentFailure) -> String {
    match failure {
        AgentFailure::NeedsReplace { what } => format!(
            "it already has a server named nexus that points at {what}; open Agents to replace it"
        ),
        AgentFailure::Other(text) => text.clone(),
    }
}

/// The notice for the result of connecting or disconnecting one or more agents.
pub fn agents_notice(reports: &[AgentReport]) -> Notice {
    let mut done = Vec::new();
    let mut failed = Vec::new();
    let mut extra = String::new();
    for report in reports {
        let name = report.agent.name();
        match &report.result {
            Ok(change) => {
                done.push(match change.kind {
                    ChangeKind::Added | ChangeKind::Updated | ChangeKind::Replaced => {
                        format!("Connected {name}. Restart it, or start a new session, to pick Nexus up.")
                    }
                    ChangeKind::Removed => format!("Disconnected {name}: the nexus entry was removed."),
                    ChangeKind::Unchanged => format!("{name} is already set as wanted."),
                });
                if change.kind != ChangeKind::Unchanged && !change.file.is_empty() {
                    extra.push_str(&format!(" Settings file: {}.", change.file));
                }
                if let Some(backup) = &change.backup {
                    extra.push_str(&format!(" The old file was saved as {backup}."));
                }
                if change.project_entries > 0 {
                    extra.push_str(&format!(
                        " Warning: {}",
                        crate::agents::overrides_text(
                            change.project_entries,
                            &change.project_folders
                        )
                    ));
                }
            }
            Err(failure) => failed.push((name, failure_text(failure))),
        }
    }
    if failed.is_empty() {
        return Notice {
            kind: NoticeKind::Info,
            text: format!("{}{extra}", done.join(" ")),
            link: None,
        };
    }
    let problems = failed
        .iter()
        .map(|(name, why)| format!("{name}: {why}"))
        .collect::<Vec<_>>()
        .join(" ");
    let text = if done.is_empty() {
        format!("Could not connect. {problems}")
    } else {
        format!("{}{extra} Not done: {problems}", done.join(" "))
    };
    Notice {
        kind: NoticeKind::Error,
        text,
        link: None,
    }
}
