//! Shared fakes for the gateway tests: a fake provider, a spying secret store and
//! one shared event log, so a test can prove what was (and was not) touched and in
//! which order.
#![allow(dead_code)]

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use nexus_core::accounts::AccountStore;
use nexus_core::catalog::{Catalog, Service};
use nexus_core::config_dir::ConfigPaths;
use nexus_core::gateway::{ExecuteRequest, Gateway, Provider, ProviderError};
use nexus_core::policy::{ToolInfo, ToolKind};
use nexus_core::secrets::{MemorySecretStore, Secret, SecretError, SecretStore, secret_key};
use serde_json::{Value, json};
use tempfile::TempDir;

/// What a test can observe. Tokens are plain strings here because this is test code.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    SecretRead(String),
    ListTools {
        service: String,
        token: String,
    },
    Call {
        service: String,
        tool: String,
        args: Value,
        token: String,
        /// The audit file as it was at the moment the provider was called.
        audit_snapshot: String,
    },
}

pub type Events = Arc<Mutex<Vec<Event>>>;

pub fn calls(events: &Events) -> Vec<Event> {
    events
        .lock()
        .unwrap()
        .iter()
        .filter(|e| matches!(e, Event::Call { .. }))
        .cloned()
        .collect()
}

/// A secret store that records every read.
pub struct SpySecrets {
    pub inner: MemorySecretStore,
    pub events: Events,
}

impl SecretStore for SpySecrets {
    fn get(&self, key: &str) -> Result<Option<Secret>, SecretError> {
        self.events
            .lock()
            .unwrap()
            .push(Event::SecretRead(key.to_string()));
        self.inner.get(key)
    }
    fn set(&self, key: &str, value: &Secret) -> Result<(), SecretError> {
        self.inner.set(key, value)
    }
    fn delete(&self, key: &str) -> Result<(), SecretError> {
        self.inner.delete(key)
    }
}

/// How the fake provider should misbehave on the next call.
#[derive(Clone)]
pub enum Fail {
    Unauthorized,
    /// An error whose text contains the token it was called with.
    LeaksToken,
}

pub struct FakeProvider {
    pub events: Events,
    pub tools: HashMap<String, Vec<ToolInfo>>,
    pub audit_path: PathBuf,
    pub fail: Arc<Mutex<Option<Fail>>>,
}

impl Provider for FakeProvider {
    fn list_tools(
        &self,
        service: &Service,
        token: &Secret,
    ) -> Result<Vec<ToolInfo>, ProviderError> {
        self.events.lock().unwrap().push(Event::ListTools {
            service: service.id.clone(),
            token: token.expose().to_string(),
        });
        Ok(self.tools.get(&service.id).cloned().unwrap_or_default())
    }

    fn call_tool(
        &self,
        service: &Service,
        token: &Secret,
        tool: &str,
        arguments: &Value,
    ) -> Result<Value, ProviderError> {
        let audit_snapshot = std::fs::read_to_string(&self.audit_path).unwrap_or_default();
        self.events.lock().unwrap().push(Event::Call {
            service: service.id.clone(),
            tool: tool.to_string(),
            args: arguments.clone(),
            token: token.expose().to_string(),
            audit_snapshot,
        });
        match self.fail.lock().unwrap().clone() {
            Some(Fail::Unauthorized) => Err(ProviderError::Unauthorized),
            Some(Fail::LeaksToken) => Err(ProviderError::Failed(format!(
                "upstream said no to {}",
                token.expose()
            ))),
            None => Ok(json!({ "ok": tool, "service": service.id })),
        }
    }
}

/// The tool list of a pretend Linear, taken from the Node remote-service tests.
pub fn linear_tools() -> Vec<ToolInfo> {
    vec![
        ToolInfo::new("list_issues", ToolKind::Read),
        ToolInfo::new("create_issue", ToolKind::Destructive), // no annotations at all
        ToolInfo::new("delete_issue", ToolKind::Destructive),
        ToolInfo::new("add_comment", ToolKind::Write),
        ToolInfo::new("contradiction", ToolKind::Destructive), // claims read-only and destructive
    ]
}

/// One account to create: service, label, and the token to put in the secret store.
pub struct Seed {
    pub service: &'static str,
    pub label: &'static str,
    pub token: Option<&'static str>,
}

pub fn seed(service: &'static str, label: &'static str, token: &'static str) -> Seed {
    Seed {
        service,
        label,
        token: Some(token),
    }
}

pub struct Fixture {
    pub dir: TempDir,
    pub paths: ConfigPaths,
    pub events: Events,
    pub fail: Arc<Mutex<Option<Fail>>>,
    pub gateway: Gateway<SpySecrets, FakeProvider>,
    pub secrets: MemorySecretStore,
    /// `service/label` -> account id.
    pub ids: HashMap<String, String>,
}

impl Fixture {
    pub fn new(seeds: &[Seed]) -> Self {
        Self::with_catalog(Catalog::builtin(), seeds)
    }

    pub fn with_catalog(catalog: Catalog, seeds: &[Seed]) -> Self {
        Self::build(catalog, seeds, false)
    }

    /// A gateway that re-reads `added-services.json` on every call, as `nexus serve` does.
    pub fn watching_added_services(seeds: &[Seed]) -> Self {
        Self::build(Catalog::builtin(), seeds, true)
    }

    fn build(catalog: Catalog, seeds: &[Seed], watch: bool) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let paths = ConfigPaths::new(dir.path().join("nexus-guard"));
        let events: Events = Arc::default();
        let secrets = MemorySecretStore::new();
        let mut store = AccountStore::open(&paths).unwrap();
        let mut ids = HashMap::new();
        for s in seeds {
            let account = store.add(&catalog, s.service, s.label).unwrap();
            if let Some(token) = s.token {
                secrets
                    .set(&secret_key(s.service, &account.id), &Secret::new(token))
                    .unwrap();
            }
            ids.insert(format!("{}/{}", s.service, s.label), account.id);
        }
        let mut tools = HashMap::new();
        tools.insert("linear".to_string(), linear_tools());
        tools.insert(
            "acme".to_string(),
            vec![ToolInfo::new("list_things", ToolKind::Read)],
        );
        let fail: Arc<Mutex<Option<Fail>>> = Arc::default();
        let provider = FakeProvider {
            events: events.clone(),
            tools,
            audit_path: paths.audit(),
            fail: fail.clone(),
        };
        let spy = SpySecrets {
            inner: secrets.clone(),
            events: events.clone(),
        };
        let gateway = Gateway::new(paths.clone(), catalog, spy, provider);
        let gateway = if watch {
            gateway.with_added_services()
        } else {
            gateway
        };
        Fixture {
            dir,
            paths,
            events,
            fail,
            gateway,
            secrets,
            ids,
        }
    }

    pub fn id(&self, service: &str, label: &str) -> String {
        self.ids[&format!("{service}/{label}")].clone()
    }

    /// Switch an account to safe-writes the way the app does, through the store.
    pub fn set_mode(&self, service: &str, label: &str, mode: nexus_core::policy::Mode) {
        let mut store = AccountStore::open(&self.paths).unwrap();
        store.set_mode(service, label, mode).unwrap();
    }

    pub fn audit_text(&self) -> String {
        std::fs::read_to_string(self.paths.audit()).unwrap_or_default()
    }

    pub fn audit_lines(&self) -> Vec<Value> {
        self.audit_text()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect()
    }
}

pub fn req(
    service: &str,
    account: Option<&str>,
    operation: &str,
    arguments: Value,
) -> ExecuteRequest {
    ExecuteRequest {
        agent: "test-agent".to_string(),
        service: service.to_string(),
        account: account.map(str::to_string),
        operation: operation.to_string(),
        arguments,
        check: false,
    }
}
