//! Runs the model against the real backend, the way the window does, without a window:
//! messages go through `update`, effects go through `run_effect`, results come back as
//! messages. The backend is built over a temporary folder, the in-memory keychain and a
//! pretend provider.

use std::sync::Arc;
use std::sync::atomic::AtomicU64;
use std::time::Duration;

use nexus_core::accounts::AccountStore;
use nexus_core::config_dir::ConfigPaths;
use nexus_core::secrets::{MemorySecretStore, SecretStore};
use tempfile::TempDir;
use tokio::sync::mpsc;

use crate::agents::AgentEnv;
use crate::backend::{Backend, Clock, Parts, RealBackend, run_effect};
use crate::fake::{
    FakeFetcher, FakeServiceControl, FakeSignIn, ManualClock, Outcome, RecordingOpener,
};
use crate::model::{Effect, Model, Msg, update};
use crate::service::ServiceState;
use crate::update::UpdateConfig;

pub const START_TIME: u64 = 1_800_000_000;

pub struct Harness {
    pub model: Model,
    pub backend: Arc<RealBackend>,
    pub paths: ConfigPaths,
    pub secrets: MemorySecretStore,
    pub signin: Arc<FakeSignIn>,
    pub opener: Arc<RecordingOpener>,
    pub clock: Arc<ManualClock>,
    pub service: Arc<FakeServiceControl>,
    /// The temporary home folder agent settings are written into.
    pub home: std::path::PathBuf,
    /// Everything the model asked to put on the clipboard.
    pub copied: Vec<String>,
    tx: mpsc::UnboundedSender<Msg>,
    rx: mpsc::UnboundedReceiver<Msg>,
    _dir: TempDir,
}

impl Harness {
    pub fn new() -> Harness {
        Self::build(None, true)
    }

    pub fn without_github() -> Harness {
        Self::build(None, false)
    }

    /// Use `secrets` instead of the in-memory keychain (to make it misbehave).
    pub fn with_secrets(secrets: Arc<dyn SecretStore>) -> Harness {
        Self::build(Some(secrets), true)
    }

    /// A backend whose update check uses `updates` and reads its files from `fetcher`.
    pub fn with_updates(updates: UpdateConfig, fetcher: Arc<FakeFetcher>) -> Harness {
        Self::build_with(None, true, updates, fetcher)
    }

    fn build(custom: Option<Arc<dyn SecretStore>>, github_ready: bool) -> Harness {
        // Like a release build today: no key and no address, so no check is made.
        let unset = UpdateConfig {
            public_key_b64: String::new(),
            manifest_url: String::new(),
        };
        Self::build_with(custom, github_ready, unset, Arc::new(FakeFetcher::new()))
    }

    fn build_with(
        custom: Option<Arc<dyn SecretStore>>,
        github_ready: bool,
        updates: UpdateConfig,
        fetcher: Arc<FakeFetcher>,
    ) -> Harness {
        let dir = TempDir::new().unwrap();
        let paths = ConfigPaths::new(dir.path().join("nexus-guard"));
        let secrets = MemorySecretStore::new();
        let signin = Arc::new(FakeSignIn::new(Outcome::Succeed {
            after: Duration::from_millis(30),
        }));
        let opener = Arc::new(RecordingOpener::default());
        let clock = Arc::new(ManualClock(AtomicU64::new(START_TIME)));
        let service = Arc::new(FakeServiceControl::new(ServiceState::NotRegistered));
        let home = dir.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let backend = Arc::new(RealBackend::new(Parts {
            paths: paths.clone(),
            secrets: custom.unwrap_or_else(|| Arc::new(secrets.clone())),
            signin: signin.clone(),
            opener: opener.clone(),
            clock: clock.clone(),
            agents: AgentEnv {
                home: Some(home.clone()),
                ..AgentEnv::default()
            },
            service: service.clone(),
            server_wait: Duration::ZERO,
            updates: updates.clone(),
            fetcher: fetcher.clone(),
            github_ready,
        }));
        let model = Model::new(
            backend.config_dir().display().to_string(),
            backend.services(),
            backend.load_prefs(),
        );
        let (tx, rx) = mpsc::unbounded_channel();
        Harness {
            model,
            backend,
            paths,
            secrets,
            signin,
            opener,
            clock,
            service,
            home,
            copied: Vec::new(),
            tx,
            rx,
            _dir: dir,
        }
    }

    /// The agent folders the backend sees: only the temporary home.
    pub fn backend_env(&self) -> AgentEnv {
        AgentEnv {
            home: Some(self.home.clone()),
            ..AgentEnv::default()
        }
    }

    pub fn now(&self) -> u64 {
        self.clock.now_secs()
    }

    /// Feed one message in and start whatever it asks for.
    pub fn send(&mut self, msg: Msg) {
        let now = self.now();
        let effects = update(&mut self.model, msg, now);
        self.start(effects);
    }

    fn start(&mut self, effects: Vec<Effect>) {
        for effect in effects {
            if let Effect::Copy(text) = &effect {
                self.copied.push(text.expose().to_string());
                continue;
            }
            let backend: Arc<dyn Backend> = self.backend.clone();
            let tx = self.tx.clone();
            tokio::spawn(async move {
                if let Some(msg) = run_effect(backend, effect).await {
                    let _ = tx.send(msg);
                }
            });
        }
    }

    /// Deliver results until `done` is true. It returns the moment the condition holds; the
    /// limit is only how long a loaded machine (a busy Windows runner) gets before this is
    /// called a failure, so it is generous. Panics after thirty seconds.
    pub async fn until(&mut self, what: &str, done: impl Fn(&Model) -> bool) {
        let give_up = tokio::time::Instant::now() + Duration::from_secs(30);
        while !done(&self.model) {
            let wait = give_up.saturating_duration_since(tokio::time::Instant::now());
            match tokio::time::timeout(wait, self.rx.recv()).await {
                Ok(Some(msg)) => self.send(msg),
                _ => panic!("timed out waiting for: {what}"),
            }
        }
    }

    /// Deliver results until nothing more arrives for a while (a second: a loaded machine
    /// can leave a gap that a shorter wait would take for the end).
    pub async fn settle(&mut self) {
        while let Ok(Some(msg)) =
            tokio::time::timeout(Duration::from_millis(1000), self.rx.recv()).await
        {
            self.send(msg);
        }
    }

    /// The links the app has opened so far, waiting a moment for any still on their way.
    pub async fn opened(&self, at_least: usize) -> Vec<String> {
        for _ in 0..1500 {
            let now = self.opener.opened.lock().unwrap().clone();
            if now.len() >= at_least {
                return now;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.opener.opened.lock().unwrap().clone()
    }

    pub fn store(&self) -> AccountStore {
        AccountStore::open(&self.paths).unwrap()
    }

    /// Open the add dialog, name the account and submit.
    pub fn start_add(&mut self, service: &str, label: &str) {
        self.send(Msg::OpenAdd {
            service_id: service.to_string(),
            existing: None,
        });
        self.send(Msg::AddLabel(label.to_string()));
        self.send(Msg::AddSubmit);
    }

    /// Add an account the way a user does, and wait for it to be saved.
    pub async fn add_account(&mut self, service: &str, label: &str) {
        self.signin.set_outcome(Outcome::Succeed {
            after: Duration::from_millis(20),
        });
        self.start_add(service, label);
        self.until("the dialog to close", |m| m.dialog.is_none())
            .await;
        self.send(Msg::Refresh);
        self.settle().await;
    }
}
