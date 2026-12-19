//! The real refresher inside the real gateway, against a fake provider that issues tokens
//! and a fake MCP service that rejects the ones it is told to: refresh before expiry,
//! once on a 401 with one retry, and the plan's `revoked: true` on a second failure.

mod common;

use std::sync::{Arc, Mutex};

use common::*;
use nexus_auth::{TokenRefresher, now_secs};
use nexus_core::accounts::AccountStore;
use nexus_core::catalog::{Catalog, Service};
use nexus_core::config_dir::ConfigPaths;
use nexus_core::gateway::{ExecuteRequest, Gateway, Outcome, Provider, ProviderError};
use nexus_core::policy::{ToolInfo, ToolKind};
use nexus_core::secrets::{MemorySecretStore, Secret, SecretStore, secret_key};
use serde_json::{Value, json};
use tokio::runtime::Handle;

/// A fake MCP service: it refuses exactly the tokens in `rejects` (or everything).
struct Service401 {
    seen: Arc<Mutex<Vec<String>>>,
    rejects: Vec<&'static str>,
    reject_all: bool,
}

impl Service401 {
    fn check(&self, token: &Secret) -> Result<(), ProviderError> {
        let token = nexus_mcp::upstream::bearer_token(token).unwrap();
        self.seen.lock().unwrap().push(token.clone());
        if self.reject_all || self.rejects.contains(&token.as_str()) {
            Err(ProviderError::Unauthorized)
        } else {
            Ok(())
        }
    }
}

impl Provider for Service401 {
    fn list_tools(&self, _: &Service, token: &Secret) -> Result<Vec<ToolInfo>, ProviderError> {
        self.check(token)?;
        Ok(vec![ToolInfo::new("list_issues", ToolKind::Read)])
    }

    fn call_tool(
        &self,
        _: &Service,
        token: &Secret,
        tool: &str,
        _: &Value,
    ) -> Result<Value, ProviderError> {
        self.check(token)?;
        Ok(json!({ "ok": tool }))
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    fake: Fake,
    gateway: Arc<Gateway<MemorySecretStore, Service401>>,
    secrets: MemorySecretStore,
    key: String,
    seen: Arc<Mutex<Vec<String>>>,
}

async fn rig(
    expires_in: i64,
    refresh_token: Option<&str>,
    reject_all: bool,
    mode: RefreshMode,
) -> Rig {
    let fake = Fake::start().await;
    fake.configure(|c| c.refresh_mode = mode);
    plant_refresh_token(&fake, "rt-SECRET-seed");
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::new(dir.path().join("nexus-guard"));
    let catalog = Catalog::builtin();
    let secrets = MemorySecretStore::new();
    let mut store = AccountStore::open(&paths).unwrap();
    let account = store.add(&catalog, "linear", "work").unwrap();
    let key = secret_key("linear", &account.id);
    let mut value = json!({
        "access_token": "at-SECRET-old",
        "expires_at": (now_secs() as i64 + expires_in),
        "token_endpoint": format!("{}/token", fake.origin()),
        "client_id": "client-abc",
        "auth_method": "none",
        "resource": "https://mcp.linear.app/mcp",
    });
    if let Some(r) = refresh_token {
        value["refresh_token"] = json!(r);
    }
    secrets.set(&key, &Secret::new(value.to_string())).unwrap();
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let refresher = TokenRefresher::with_client(Handle::current(), fake.client());
    let gateway = Arc::new(
        Gateway::new(
            paths,
            catalog,
            secrets.clone(),
            Service401 {
                seen: seen.clone(),
                rejects: vec!["at-SECRET-old"],
                reject_all,
            },
        )
        .with_refresher(refresher),
    );
    Rig {
        _dir: dir,
        fake,
        gateway,
        secrets,
        key,
        seen,
    }
}

async fn execute(rig: &Rig) -> Outcome {
    let gateway = rig.gateway.clone();
    tokio::task::spawn_blocking(move || {
        gateway.execute(&ExecuteRequest {
            agent: "test".into(),
            service: "linear".into(),
            account: Some("work".into()),
            operation: "list_issues".into(),
            arguments: json!({}),
            check: false,
        })
    })
    .await
    .unwrap()
}

fn stored_token(rig: &Rig) -> String {
    let secret = rig.secrets.get(&rig.key).unwrap().unwrap();
    nexus_mcp::upstream::bearer_token(&secret).unwrap()
}

fn token_requests(rig: &Rig) -> usize {
    rig.fake.hits("/token").len()
}

/// A token about to expire is renewed before the first request: the service never sees the old one.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_token_about_to_expire_is_renewed_before_it_is_used() {
    let r = rig(30, Some("rt-SECRET-seed"), false, RefreshMode::Rotate).await;
    assert!(matches!(execute(&r).await, Outcome::Executed(_)));
    let seen = r.seen.lock().unwrap().clone();
    assert!(seen.iter().all(|t| t != "at-SECRET-old"), "{seen:?}");
    assert_eq!(token_requests(&r), 1);
    assert_ne!(
        stored_token(&r),
        "at-SECRET-old",
        "and the new one is saved"
    );
}

/// A token the service rejects is renewed once and the call retried once (the service
/// was not told it expired: the plan's "refresh once and retry").
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_401_refreshes_once_and_the_call_goes_through() {
    let r = rig(3600, Some("rt-SECRET-seed"), false, RefreshMode::Rotate).await;
    assert!(matches!(execute(&r).await, Outcome::Executed(_)));
    let seen = r.seen.lock().unwrap().clone();
    assert_eq!(seen[0], "at-SECRET-old", "tried first");
    assert!(
        seen.len() >= 3 && seen[1..].iter().all(|t| t != "at-SECRET-old"),
        "{seen:?}"
    );
    assert_eq!(token_requests(&r), 1, "one refresh");
    assert_eq!(stored_token(&r), seen[1]);
    // The next call uses the saved token with no further refresh.
    assert!(matches!(execute(&r).await, Outcome::Executed(_)));
    assert_eq!(token_requests(&r), 1);
}

/// The second failure is the plan's `block { revoked: true }`, after exactly one refresh.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_401_is_a_revoked_block() {
    let r = rig(3600, Some("rt-SECRET-seed"), true, RefreshMode::Rotate).await;
    match execute(&r).await {
        Outcome::Blocked(block) => {
            assert!(block.revoked, "{block:?}");
            assert!(!block.reason.contains("SECRET"));
        }
        other => panic!("expected a revoked block, got {other:?}"),
    }
    assert_eq!(token_requests(&r), 1, "refreshed once, not in a loop");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_refresh_token_is_a_revoked_block() {
    let r = rig(
        3600,
        Some("rt-SECRET-seed"),
        false,
        RefreshMode::InvalidGrant,
    )
    .await;
    match execute(&r).await {
        Outcome::Blocked(block) => assert!(block.revoked),
        other => panic!("expected a revoked block, got {other:?}"),
    }
    assert_eq!(stored_token(&r), "at-SECRET-old", "nothing was saved");
}

/// A provider that is down is not the same as a sign-in that is gone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_provider_error_during_refresh_is_a_failure_not_a_revoked_block() {
    let r = rig(
        3600,
        Some("rt-SECRET-seed"),
        false,
        RefreshMode::ServerError,
    )
    .await;
    match execute(&r).await {
        Outcome::Failed(text) => {
            assert!(text.contains("Try again"), "{text}");
            assert!(!text.contains("SECRET"), "{text}");
        }
        other => panic!("expected a failure, got {other:?}"),
    }
}

/// A record with no refresh token cannot be renewed: a 401 is `revoked` at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn without_a_refresh_token_a_401_is_revoked_and_the_provider_is_not_contacted() {
    let r = rig(3600, None, false, RefreshMode::Rotate).await;
    match execute(&r).await {
        Outcome::Blocked(block) => assert!(block.revoked),
        other => panic!("expected a revoked block, got {other:?}"),
    }
    assert_eq!(token_requests(&r), 0);
}
