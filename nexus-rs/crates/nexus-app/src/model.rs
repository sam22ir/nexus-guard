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

use crate::agents::{AgentId, DetectedAgent, TOKEN_PLACEHOLDER, snippet};
use crate::hidden::Hidden;
use crate::prefs::{Prefs, ThemePref};
use crate::server::ServerStatus;

/// How long the browser has to come back. One number for the backend's wait and for the
/// countdown the model shows.
pub const BROWSER_SIGN_IN_SECS: u64 = 300;
/// The model gives up this long after the deadline if the backend has not reported, so a
/// stuck wait can never leave the dialog open for good.
pub const DEADLINE_GRACE_SECS: u64 = 3;
/// The most recent audit lines kept in memory.
pub const AUDIT_LIMIT: usize = 2000;
const MAX_LABEL_CHARS: usize = 64;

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
        result: Result<(), String>,
    },

    SetAuditFilter(AuditFilter),
    AuditSearch(String),
    SelectAudit(Option<usize>),

    ShowConnect(Option<AgentId>),
    CopySnippet(AgentId),
    CopyToken,
    CopyServeCommand,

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
    LoadAudit,
    LoadServer,
    LoadAgents,
    SetMode {
        service: String,
        label: String,
        mode: Mode,
    },
    RemoveAccount {
        service: String,
        label: String,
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dialog {
    Add(AddDialog),
    ConfirmRemove {
        service: String,
        service_name: String,
        label: String,
    },
    ConfirmReset,
}

pub struct Model {
    pub screen: Screen,
    pub prefs: Prefs,
    pub config_dir: String,
    pub services: Vec<ServiceInfo>,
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
    pub connect_agent: Option<AgentId>,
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
            connect_agent: None,
            first_run_agents: BTreeSet::new(),
            next_req: 1,
            sign_in_req: None,
            accounts_seen: false,
        }
    }

    /// What to load when the window opens.
    pub fn startup_effects() -> Vec<Effect> {
        vec![
            Effect::LoadAccounts,
            Effect::LoadAudit,
            Effect::LoadServer,
            Effect::LoadAgents,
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
        });
    }

    fn error(&mut self, text: impl Into<String>) {
        self.notice = Some(Notice {
            kind: NoticeKind::Error,
            text: text.into(),
        });
    }

    fn reload_for(&self, screen: Screen) -> Vec<Effect> {
        match screen {
            Screen::Services => vec![Effect::LoadAccounts],
            Screen::Activity => vec![Effect::LoadAudit],
            Screen::Agents => vec![Effect::LoadServer, Effect::LoadAgents, Effect::LoadAudit],
            Screen::FirstRun => vec![Effect::LoadServer, Effect::LoadAgents, Effect::LoadAccounts],
            Screen::Settings => vec![],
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
                vec![Effect::LoadServer]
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
            Ok(()) => {
                model
                    .accounts
                    .retain(|a| !(a.service == service && same_label(&a.label, &label)));
                model.info(format!(
                    "Removed {label}. Its saved sign-in was deleted from the system keychain."
                ));
                Vec::new()
            }
            Err(message) => {
                model.error(format!("Could not remove {label}: {message}"));
                vec![Effect::LoadAccounts]
            }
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
        Msg::CopySnippet(agent) => {
            let (Some(url), Some(token)) = (model.server.url(), model.server.token()) else {
                model.error("The server has not been set up yet. Run `nexus serve` first.");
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
                model.error("The server has not been set up yet. Run `nexus serve` first.");
                Vec::new()
            }
        },
        Msg::CopyServeCommand => {
            model.info("Copied `nexus serve`. Run it in a terminal.");
            vec![Effect::Copy(Hidden::new("nexus serve"))]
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
                vec![Effect::LoadAccounts, Effect::LoadServer]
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
            vec![Effect::SavePrefs(model.prefs.clone()), Effect::LoadAccounts]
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
