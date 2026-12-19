//! A pretend provider for tests and for the `demo` build. It never touches the network.
//! A sign-in "succeeds" by adding the account and putting a made-up token in whatever
//! secret store it is given, so the demo build pairs it with the in-memory keychain.

use std::sync::Mutex;
use std::time::Duration;

use nexus_auth::{AccountTarget, AuthError, CancelHandle, RevokeOutcome, SignInKind, sign_in_kind};
use nexus_core::accounts::{Account, AccountStore};
use nexus_core::catalog::{Catalog, Service};
use nexus_core::secrets::{Secret, SecretStore, secret_key};

use crate::hidden::Hidden;
use crate::model::AttemptInfo;
use crate::signin::{Attempt, Completed, Fut, SignInDriver};

/// How a pretend sign-in ends.
#[derive(Debug, Clone)]
pub enum Outcome {
    /// Succeeds this long after `wait` starts.
    Succeed { after: Duration },
    /// Fails with this error this long after `wait` starts.
    Fail { after: Duration, error: AuthError },
    /// Waits until cancelled or until the deadline.
    Hang,
}

pub struct FakeSignIn {
    outcome: Mutex<Outcome>,
    begin_error: Mutex<Option<AuthError>>,
    begun: Mutex<Vec<String>>,
    revoke_outcome: Mutex<RevokeOutcome>,
    revoke_delay: Mutex<Duration>,
    revoked: Mutex<Vec<String>>,
}

impl FakeSignIn {
    pub fn new(outcome: Outcome) -> FakeSignIn {
        FakeSignIn {
            outcome: Mutex::new(outcome),
            begin_error: Mutex::new(None),
            begun: Mutex::new(Vec::new()),
            revoke_outcome: Mutex::new(RevokeOutcome::Revoked),
            revoke_delay: Mutex::new(Duration::ZERO),
            revoked: Mutex::new(Vec::new()),
        }
    }

    /// What asking the pretend provider to revoke a sign-in answers from now on.
    pub fn set_revoke_outcome(&self, outcome: RevokeOutcome) {
        *self.revoke_outcome.lock().unwrap() = outcome;
    }

    /// How long the pretend provider takes to answer a revoke.
    pub fn set_revoke_delay(&self, delay: Duration) {
        *self.revoke_delay.lock().unwrap() = delay;
    }

    /// The services `revoke` was called for, in order. Never the record that was sent.
    pub fn revoked(&self) -> Vec<String> {
        self.revoked.lock().unwrap().clone()
    }

    pub fn set_outcome(&self, outcome: Outcome) {
        *self.outcome.lock().unwrap() = outcome;
    }

    /// The next `begin` fails with this error.
    pub fn fail_next_begin(&self, error: AuthError) {
        *self.begin_error.lock().unwrap() = Some(error);
    }

    /// The services `begin` was called for, in order.
    pub fn begun(&self) -> Vec<String> {
        self.begun.lock().unwrap().clone()
    }
}

impl SignInDriver for FakeSignIn {
    fn begin(&self, service: Service) -> Fut<Result<Box<dyn Attempt>, AuthError>> {
        self.begun.lock().unwrap().push(service.id.clone());
        let failure = self.begin_error.lock().unwrap().take();
        let outcome = self.outcome.lock().unwrap().clone();
        Box::pin(async move {
            if let Some(error) = failure {
                return Err(error);
            }
            let Some(kind) = sign_in_kind(&service) else {
                return Err(AuthError::NotSupported("No sign-in address.".to_string()));
            };
            Ok(Box::new(FakeAttempt {
                service_id: service.id,
                kind,
                outcome,
                cancel: CancelHandle::new(),
            }) as Box<dyn Attempt>)
        })
    }

    fn revoke(&self, service: Service, record: Secret) -> Fut<RevokeOutcome> {
        // The pretend provider never looks at the record.
        drop(record);
        let outcome = self.revoke_now(&service);
        let delay = *self.revoke_delay.lock().unwrap();
        Box::pin(async move {
            if !delay.is_zero() {
                tokio::time::sleep(delay).await;
            }
            outcome
        })
    }
}

impl FakeSignIn {
    fn revoke_now(&self, service: &Service) -> RevokeOutcome {
        self.revoked.lock().unwrap().push(service.id.clone());
        *self.revoke_outcome.lock().unwrap()
    }
}

struct FakeAttempt {
    service_id: String,
    kind: SignInKind,
    outcome: Outcome,
    cancel: CancelHandle,
}

impl Attempt for FakeAttempt {
    fn info(&self) -> AttemptInfo {
        match self.kind {
            SignInKind::Browser => AttemptInfo::Browser {
                url: Hidden::new(format!(
                    "https://sign-in.example.invalid/{}/authorize?demo=1",
                    self.service_id
                )),
            },
            SignInKind::DeviceCode => AttemptInfo::Device {
                user_code: Hidden::new("WDJB-MJHT"),
                verification_uri: "https://github.com/login/device".to_string(),
                expires_in_secs: 900,
            },
        }
    }

    fn cancel_handle(&self) -> CancelHandle {
        self.cancel.clone()
    }

    fn wait(self: Box<Self>, deadline: Duration) -> Fut<Result<Box<dyn Completed>, AuthError>> {
        Box::pin(async move {
            let started = tokio::time::Instant::now();
            loop {
                if self.cancel.is_cancelled() {
                    return Err(AuthError::Cancelled);
                }
                let elapsed = started.elapsed();
                match &self.outcome {
                    Outcome::Succeed { after } if elapsed >= *after => {
                        return Ok(
                            Box::new(FakeCompleted(self.service_id.clone())) as Box<dyn Completed>
                        );
                    }
                    Outcome::Fail { after, error } if elapsed >= *after => {
                        return Err(error.clone());
                    }
                    _ => {}
                }
                if elapsed >= deadline {
                    return Err(AuthError::TimedOut);
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
    }
}

struct FakeCompleted(String);

impl Completed for FakeCompleted {
    fn save(
        self: Box<Self>,
        store: &mut AccountStore,
        catalog: &Catalog,
        secrets: &dyn SecretStore,
        target: AccountTarget<'_>,
    ) -> Result<Account, AuthError> {
        let token = Secret::new(
            r#"{"access_token":"fake-access-token-for-demo","refresh_token":"fake-refresh-token-for-demo"}"#,
        );
        match target {
            AccountTarget::New { label } => {
                let account = store.add(catalog, &self.0, label)?;
                secrets
                    .set(&secret_key(&account.service, &account.id), &token)
                    .map_err(|e| AuthError::Store(e.to_string()))?;
                Ok(account)
            }
            AccountTarget::Existing { label } => {
                let wanted = label.trim().to_lowercase();
                let account = store
                    .accounts()
                    .iter()
                    .find(|a| a.service == self.0 && a.label.to_lowercase() == wanted)
                    .cloned()
                    .ok_or_else(|| AuthError::Store("No such account.".to_string()))?;
                secrets
                    .set(&secret_key(&account.service, &account.id), &token)
                    .map_err(|e| AuthError::Store(e.to_string()))?;
                Ok(account)
            }
        }
    }
}

/// Opens nothing: for the demo build, whose pretend sign-in links go nowhere.
pub struct NoOpener;

impl crate::backend::LinkOpener for NoOpener {
    fn open(&self, _url: &str) -> Result<(), String> {
        Ok(())
    }
}

/// Remembers every link it was asked to open (tests).
#[derive(Default)]
pub struct RecordingOpener {
    pub opened: Mutex<Vec<String>>,
}

impl crate::backend::LinkOpener for RecordingOpener {
    fn open(&self, url: &str) -> Result<(), String> {
        self.opened.lock().unwrap().push(url.to_string());
        Ok(())
    }
}

/// A clock that only moves when told to (tests).
pub struct ManualClock(pub std::sync::atomic::AtomicU64);

impl crate::backend::Clock for ManualClock {
    fn now_secs(&self) -> u64 {
        self.0.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// `2026-12-18T14:03:22.000Z` for a unix time (the audit log's format).
#[cfg(feature = "demo")]
fn rfc3339_utc(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rest = secs % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if month <= 2 { year + 1 } else { year };
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.000Z",
        rest / 3600,
        rest % 3600 / 60,
        rest % 60
    )
}

/// A believable home for `--demo`: Claude Code and Codex look installed, and Claude Code's
/// settings still have a `nexus` entry for the old Node server on port 3939, so the Agents
/// screen has something to replace. Writes only inside `home`, which is a demo folder.
#[cfg(feature = "demo")]
pub fn seed_demo_home(home: &std::path::Path) -> Result<(), String> {
    std::fs::create_dir_all(home.join(".claude")).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(home.join(".codex")).map_err(|e| e.to_string())?;
    // Two projects that carry their own `nexus` entry, so the Agents screen has its
    // "projects use their own nexus entry" chip. Claude Code lists them by absolute path.
    let projects = home.join("demo-projects");
    let mut listed = Vec::new();
    for name in ["acme-site", "docs-portal"] {
        let folder = projects.join(name);
        std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
        std::fs::write(
            folder.join(".mcp.json"),
            r#"{ "mcpServers": { "nexus": { "type": "http", "url": "http://127.0.0.1:3939/mcp" } } }"#,
        )
        .map_err(|e| e.to_string())?;
        listed.push(format!("{:?}: {{}}", folder.display().to_string()));
    }
    std::fs::write(
        home.join(".claude.json"),
        format!(
            r#"{{
  "theme": "dark",
  "projects": {{ {} }},
  "mcpServers": {{
    "nexus": {{ "type": "http", "url": "http://127.0.0.1:3939/mcp" }}
  }}
}}
"#,
            listed.join(", ")
        ),
    )
    .map_err(|e| e.to_string())
}

/// Sample accounts, modes and activity for `--demo`, written into the (temporary) config
/// folder and the in-memory keychain. Does nothing if the folder already has accounts.
#[cfg(feature = "demo")]
pub fn seed_demo_data(
    paths: &nexus_core::config_dir::ConfigPaths,
    secrets: &dyn SecretStore,
) -> Result<(), String> {
    use nexus_core::audit::AuditEntry;
    use nexus_core::catalog::Catalog;
    use nexus_core::fsutil::{atomic_write, create_private_dir_all};
    use nexus_core::policy::{Mode, Verdict};

    /// One seeded audit line: seconds ago, agent, service, account, operation, decision, reason.
    type DemoLine = (
        u64,
        &'static str,
        &'static str,
        Option<&'static str>,
        &'static str,
        Verdict,
        &'static str,
    );

    let mut store = AccountStore::open(paths).map_err(|e| e.to_string())?;
    if !store.accounts().is_empty() {
        return Ok(());
    }
    let catalog = Catalog::builtin();
    let token = Secret::new(r#"{"access_token":"fake-access-token-for-demo"}"#);
    for (service, label) in [
        ("supabase", "Work"),
        ("supabase", "Personal"),
        ("github", "Alex"),
        ("vercel", "Client A"),
        ("vercel", "Side project"),
    ] {
        let account = store
            .add(&catalog, service, label)
            .map_err(|e| e.to_string())?;
        secrets
            .set(&secret_key(&account.service, &account.id), &token)
            .map_err(|e| e.to_string())?;
    }
    store
        .set_mode("vercel", "Side project", Mode::SafeWrites)
        .map_err(|e| e.to_string())?;

    let now = nexus_auth::now_secs();
    let lines: [DemoLine; 11] = [
        (
            3600,
            "claude-code",
            "supabase",
            Some("Work"),
            "list_projects",
            Verdict::Allow,
            "list_projects is a read operation",
        ),
        (
            3300,
            "claude-code",
            "supabase",
            Some("Work"),
            "get_project",
            Verdict::Allow,
            "get_project is a read operation",
        ),
        (
            3100,
            "claude-code",
            "supabase",
            Some("Work"),
            "execute_sql",
            Verdict::Block,
            "execute_sql is not on Nexus's read list for Supabase, so it is blocked in every mode",
        ),
        (
            2400,
            "codex-mcp-client",
            "github",
            Some("Alex"),
            "list_pull_requests",
            Verdict::Allow,
            "list_pull_requests is a read operation",
        ),
        (
            2100,
            "codex-mcp-client",
            "github",
            Some("Alex"),
            "create_issue",
            Verdict::Block,
            "create_issue is not on Nexus's read list for GitHub, so it is blocked in every mode",
        ),
        (
            1500,
            "opencode",
            "vercel",
            Some("Client A"),
            "list_deployments",
            Verdict::Allow,
            "list_deployments is read-only",
        ),
        (
            1400,
            "opencode",
            "vercel",
            Some("Client A"),
            "create_deployment",
            Verdict::Block,
            "This account is read-only. Switch it to safe-writes in Nexus.",
        ),
        (
            900,
            "opencode",
            "vercel",
            Some("Side project"),
            "create_deployment",
            Verdict::Allow,
            "write allowed: account 'Side project' is set to safe-writes",
        ),
        (
            600,
            "claude-code",
            "vercel",
            Some("Side project"),
            "delete_project",
            Verdict::Block,
            "delete_project is destructive and never runs",
        ),
        (
            300,
            "claude-code",
            "supabase",
            None,
            "list_projects",
            Verdict::Block,
            "You have 2 Supabase accounts: Work and Personal. Name one with the account argument.",
        ),
        (
            60,
            "claude-code",
            "supabase",
            Some("Personal"),
            "list_organizations",
            Verdict::Allow,
            "list_organizations is a read operation",
        ),
    ];
    let mut body = String::new();
    for (ago, agent, service, account, operation, decision, reason) in lines {
        let entry = AuditEntry {
            ts: rfc3339_utc(now.saturating_sub(ago)),
            agent: agent.to_string(),
            service: service.to_string(),
            account: account.map(str::to_string),
            operation: operation.to_string(),
            decision,
            reason: reason.to_string(),
            check: false,
        };
        body.push_str(&serde_json::to_string(&entry).map_err(|e| e.to_string())?);
        body.push('\n');
    }
    create_private_dir_all(&paths.dir()).map_err(|e| e.to_string())?;
    atomic_write(&paths.audit(), body.as_bytes()).map_err(|e| e.to_string())?;
    Ok(())
}

// ---- login service ---------------------------------------------------------------------

use crate::service::{CommandResult, CommandRunner, ServiceControl, ServiceState};

/// A command runner that runs nothing: it records every call and answers from a script.
/// An answer is picked by the first rule whose text is contained in `program args...`;
/// with no matching rule the command succeeds with no output.
#[derive(Default)]
pub struct FakeRunner {
    calls: Mutex<Vec<String>>,
    rules: Mutex<Vec<(String, CommandResult)>>,
}

impl FakeRunner {
    pub fn new() -> FakeRunner {
        FakeRunner::default()
    }

    /// Answer commands whose text contains `pattern` with `result`.
    pub fn when(&self, pattern: &str, result: CommandResult) {
        self.rules
            .lock()
            .unwrap()
            .push((pattern.to_string(), result));
    }

    /// Every command run so far, as `program arg arg`.
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }
}

impl CommandRunner for std::sync::Arc<FakeRunner> {
    fn run(&self, program: &str, args: &[String]) -> CommandResult {
        let line = std::iter::once(program)
            .chain(args.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ");
        self.calls.lock().unwrap().push(line.clone());
        self.rules
            .lock()
            .unwrap()
            .iter()
            .find(|(pattern, _)| line.contains(pattern))
            .map(|(_, result)| result.clone())
            .unwrap_or(CommandResult {
                ok: true,
                ..CommandResult::default()
            })
    }
}

/// A login service that is only a few flags. For the panel's tests and `--demo`.
pub struct FakeServiceControl {
    state: Mutex<ServiceState>,
    calls: Mutex<Vec<String>>,
    fail_with: Mutex<Option<String>>,
}

impl FakeServiceControl {
    pub fn new(state: ServiceState) -> FakeServiceControl {
        FakeServiceControl {
            state: Mutex::new(state),
            calls: Mutex::new(Vec::new()),
            fail_with: Mutex::new(None),
        }
    }

    /// Every call so far: `register(start)`, `start`, `stop`, `unregister`.
    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    /// The next register/start/stop/unregister fails with this text.
    pub fn fail_next(&self, message: &str) {
        *self.fail_with.lock().unwrap() = Some(message.to_string());
    }

    pub fn set_state(&self, state: ServiceState) {
        *self.state.lock().unwrap() = state;
    }

    fn record(&self, call: &str) -> Result<(), String> {
        self.calls.lock().unwrap().push(call.to_string());
        match self.fail_with.lock().unwrap().take() {
            Some(message) => Err(message),
            None => Ok(()),
        }
    }
}

impl ServiceControl for FakeServiceControl {
    fn state(&self) -> ServiceState {
        self.state.lock().unwrap().clone()
    }

    fn register(&self, start: bool) -> Result<(), String> {
        self.record(&format!("register({start})"))?;
        *self.state.lock().unwrap() = ServiceState::Registered {
            running: start,
            up_to_date: true,
        };
        Ok(())
    }

    fn start(&self) -> Result<(), String> {
        self.record("start")?;
        let mut state = self.state.lock().unwrap();
        if let ServiceState::Registered { running, .. } = &mut *state {
            *running = true;
        }
        Ok(())
    }

    fn stop(&self) -> Result<(), String> {
        self.record("stop")?;
        let mut state = self.state.lock().unwrap();
        if let ServiceState::Registered { running, .. } = &mut *state {
            *running = false;
        }
        Ok(())
    }

    fn unregister(&self) -> Result<(), String> {
        self.record("unregister")?;
        *self.state.lock().unwrap() = ServiceState::NotRegistered;
        Ok(())
    }
}

/// Serves fixture files for update checks and records what was asked for. It never touches
/// the network.
#[derive(Default)]
pub struct FakeFetcher {
    files: Mutex<std::collections::HashMap<String, Result<Vec<u8>, String>>>,
    asked: Mutex<Vec<String>>,
}

impl FakeFetcher {
    pub fn new() -> FakeFetcher {
        FakeFetcher::default()
    }

    pub fn serve(&self, url: &str, body: &[u8]) {
        self.files
            .lock()
            .unwrap()
            .insert(url.to_string(), Ok(body.to_vec()));
    }

    pub fn fail(&self, url: &str, why: &str) {
        self.files
            .lock()
            .unwrap()
            .insert(url.to_string(), Err(why.to_string()));
    }

    /// Every address asked for, in order.
    pub fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

impl crate::update::Fetcher for FakeFetcher {
    fn get<'a>(&'a self, url: &'a str) -> crate::update::Fut<'a, Result<Vec<u8>, String>> {
        self.asked.lock().unwrap().push(url.to_string());
        let found = self.files.lock().unwrap().get(url).cloned();
        Box::pin(async move {
            found.unwrap_or_else(|| {
                Err("The update server did not give the information.".to_string())
            })
        })
    }
}
