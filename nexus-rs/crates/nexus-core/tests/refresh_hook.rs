//! The gateway's refresh hook: when it asks for a refresh, what it does with each answer,
//! and that a refresh never changes the order of checks. The refresher and the provider
//! are fakes that follow a script; `nexus-auth`'s tests run the real refresher.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use nexus_core::accounts::AccountStore;
use nexus_core::catalog::{Catalog, Service};
use nexus_core::config_dir::ConfigPaths;
use nexus_core::gateway::{
    CredentialRefresher, ExecuteRequest, Gateway, Outcome, Provider, ProviderError, RefreshOutcome,
    RefreshReason, RefreshRequest,
};
use nexus_core::policy::{ToolInfo, ToolKind};
use nexus_core::secrets::{MemorySecretStore, Secret, SecretStore, secret_key};
use serde_json::{Value, json};

type Log = Arc<Mutex<Vec<String>>>;

/// Accepts a token only if it is in the list for that call kind.
struct TokenProvider {
    log: Log,
    list_accepts: Vec<&'static str>,
    call_accepts: Vec<&'static str>,
}

impl Provider for TokenProvider {
    fn list_tools(&self, _: &Service, token: &Secret) -> Result<Vec<ToolInfo>, ProviderError> {
        self.log
            .lock()
            .unwrap()
            .push(format!("list:{}", token.expose()));
        if self.list_accepts.contains(&token.expose()) {
            Ok(vec![ToolInfo::new("list_issues", ToolKind::Read)])
        } else {
            Err(ProviderError::Unauthorized)
        }
    }

    fn call_tool(
        &self,
        _: &Service,
        token: &Secret,
        tool: &str,
        _: &Value,
    ) -> Result<Value, ProviderError> {
        self.log
            .lock()
            .unwrap()
            .push(format!("call:{}", token.expose()));
        if self.call_accepts.contains(&token.expose()) {
            Ok(json!({ "ok": tool }))
        } else {
            Err(ProviderError::Unauthorized)
        }
    }
}

type Script = Box<dyn Fn(RefreshReason, &Secret) -> RefreshOutcomeSpec + Send + Sync>;

/// What the fake refresher answers (built into a real `RefreshOutcome` per call).
enum RefreshOutcomeSpec {
    Unchanged,
    Renewed(&'static str),
    Revoked,
    Failed(String),
}

struct ScriptRefresher {
    reasons: Arc<Mutex<Vec<RefreshReason>>>,
    script: Script,
    pending: Mutex<VecDeque<()>>,
}

impl CredentialRefresher for ScriptRefresher {
    fn refresh(&self, request: &RefreshRequest<'_>) -> RefreshOutcome {
        self.reasons.lock().unwrap().push(request.reason);
        let _ = &self.pending;
        match (self.script)(request.reason, request.current) {
            RefreshOutcomeSpec::Unchanged => RefreshOutcome::Unchanged,
            RefreshOutcomeSpec::Revoked => RefreshOutcome::Revoked,
            RefreshOutcomeSpec::Failed(m) => RefreshOutcome::Failed(m),
            RefreshOutcomeSpec::Renewed(token) => {
                // The contract: a renewed credential is saved before it is returned.
                let renewed = Secret::new(token);
                request.secrets.set(request.key, &renewed).unwrap();
                RefreshOutcome::Renewed(renewed)
            }
        }
    }
}

struct Rig {
    _dir: tempfile::TempDir,
    gateway: Gateway<MemorySecretStore, TokenProvider>,
    secrets: MemorySecretStore,
    key: String,
    log: Log,
    reasons: Arc<Mutex<Vec<RefreshReason>>>,
}

fn rig(list_accepts: Vec<&'static str>, call_accepts: Vec<&'static str>, script: Script) -> Rig {
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::new(dir.path().join("nexus-guard"));
    let catalog = Catalog::builtin();
    let secrets = MemorySecretStore::new();
    let mut store = AccountStore::open(&paths).unwrap();
    let account = store.add(&catalog, "linear", "work").unwrap();
    let key = secret_key("linear", &account.id);
    secrets.set(&key, &Secret::new("old")).unwrap();
    let log: Log = Arc::default();
    let reasons: Arc<Mutex<Vec<RefreshReason>>> = Arc::default();
    let gateway = Gateway::new(
        paths,
        catalog,
        secrets.clone(),
        TokenProvider {
            log: log.clone(),
            list_accepts,
            call_accepts,
        },
    )
    .with_refresher(ScriptRefresher {
        reasons: reasons.clone(),
        script,
        pending: Mutex::default(),
    });
    Rig {
        _dir: dir,
        gateway,
        secrets,
        key,
        log,
        reasons,
    }
}

fn request() -> ExecuteRequest {
    ExecuteRequest {
        agent: "test".into(),
        service: "linear".into(),
        account: Some("work".into()),
        operation: "list_issues".into(),
        arguments: json!({}),
        check: false,
    }
}

fn stored(rig: &Rig) -> String {
    rig.secrets
        .get(&rig.key)
        .unwrap()
        .unwrap()
        .expose()
        .to_string()
}

/// A credential that is due is renewed before anything is sent, and the new one is used
/// for the tool list and the call.
#[test]
fn a_credential_that_is_due_is_renewed_before_it_is_used() {
    let r = rig(
        vec!["new"],
        vec!["new"],
        Box::new(|reason, _| match reason {
            RefreshReason::Due => RefreshOutcomeSpec::Renewed("new"),
            RefreshReason::Rejected => RefreshOutcomeSpec::Unchanged,
        }),
    );
    assert!(matches!(
        r.gateway.execute(&request()),
        Outcome::Executed(_)
    ));
    assert_eq!(*r.log.lock().unwrap(), ["list:new", "call:new"]);
    assert_eq!(*r.reasons.lock().unwrap(), [RefreshReason::Due]);
    assert_eq!(stored(&r), "new");
}

/// A refresh that cannot be done while the credential is only "due" does not stop the call:
/// the old credential is tried.
#[test]
fn a_failed_due_refresh_still_tries_the_old_credential() {
    let r = rig(
        vec!["old"],
        vec!["old"],
        Box::new(|_, _| RefreshOutcomeSpec::Failed("network".into())),
    );
    assert!(matches!(
        r.gateway.execute(&request()),
        Outcome::Executed(_)
    ));
    assert_eq!(*r.log.lock().unwrap(), ["list:old", "call:old"]);
}

/// A 401 on the tool list renews once and retries once; the call then uses the new token.
#[test]
fn a_401_on_the_tool_list_refreshes_once_and_retries() {
    let r = rig(
        vec!["new"],
        vec!["new"],
        Box::new(|reason, _| match reason {
            RefreshReason::Due => RefreshOutcomeSpec::Unchanged,
            RefreshReason::Rejected => RefreshOutcomeSpec::Renewed("new"),
        }),
    );
    assert!(matches!(
        r.gateway.execute(&request()),
        Outcome::Executed(_)
    ));
    assert_eq!(*r.log.lock().unwrap(), ["list:old", "list:new", "call:new"]);
    assert_eq!(
        *r.reasons.lock().unwrap(),
        [RefreshReason::Due, RefreshReason::Rejected]
    );
    assert_eq!(stored(&r), "new");
}

/// A 401 on the call itself (the tool list was fine) renews once and retries once.
#[test]
fn a_401_on_the_call_refreshes_once_and_retries() {
    let r = rig(
        vec!["old", "new"],
        vec!["new"],
        Box::new(|reason, _| match reason {
            RefreshReason::Due => RefreshOutcomeSpec::Unchanged,
            RefreshReason::Rejected => RefreshOutcomeSpec::Renewed("new"),
        }),
    );
    assert!(matches!(
        r.gateway.execute(&request()),
        Outcome::Executed(_)
    ));
    assert_eq!(*r.log.lock().unwrap(), ["list:old", "call:old", "call:new"]);
}

/// The second 401, after a refresh, is the plan's `revoked: true` block, and it does not
/// refresh a second time.
#[test]
fn a_second_401_is_a_revoked_block_and_does_not_refresh_again() {
    let r = rig(
        vec![],
        vec![],
        Box::new(|reason, _| match reason {
            RefreshReason::Due => RefreshOutcomeSpec::Unchanged,
            RefreshReason::Rejected => RefreshOutcomeSpec::Renewed("new"),
        }),
    );
    match r.gateway.execute(&request()) {
        Outcome::Blocked(block) => {
            assert!(block.revoked, "{block:?}");
            assert!(block.reason.contains("sign in"), "{}", block.reason);
        }
        other => panic!("expected a revoked block, got {other:?}"),
    }
    assert_eq!(
        *r.reasons.lock().unwrap(),
        [RefreshReason::Due, RefreshReason::Rejected],
        "one refresh on rejection, not two"
    );
    assert_eq!(*r.log.lock().unwrap(), ["list:old", "list:new"]);
}

/// A refresh token the provider refuses, or a credential that cannot be renewed, is revoked.
#[test]
fn a_refused_or_unrenewable_credential_is_a_revoked_block() {
    for answer in [
        || RefreshOutcomeSpec::Revoked,
        || RefreshOutcomeSpec::Unchanged,
    ] {
        let r = rig(vec![], vec![], Box::new(move |_, _| answer()));
        match r.gateway.execute(&request()) {
            Outcome::Blocked(block) => assert!(block.revoked),
            other => panic!("expected a revoked block, got {other:?}"),
        }
        assert_eq!(stored(&r), "old", "nothing was saved");
    }
}

/// A refresh that could not be done (network down) is a failure to retry, not "sign in
/// again", and its text never carries the credential.
#[test]
fn a_refresh_that_could_not_run_is_a_failure_not_a_revoked_block() {
    let r = rig(
        vec![],
        vec![],
        Box::new(|reason, current| match reason {
            RefreshReason::Due => RefreshOutcomeSpec::Unchanged,
            // A careless refresher that put the credential in its message.
            RefreshReason::Rejected => {
                RefreshOutcomeSpec::Failed(format!("could not reach it with {}", current.expose()))
            }
        }),
    );
    match r.gateway.execute(&request()) {
        Outcome::Failed(text) => {
            assert!(text.contains("Try again"), "{text}");
            assert!(
                text.contains("[redacted]"),
                "the credential was removed: {text}"
            );
            assert!(!text.contains("with old"), "{text}");
        }
        other => panic!("expected a failure, got {other:?}"),
    }
}

/// `request_access` goes through the same path, so it refreshes too.
#[test]
fn request_access_also_refreshes() {
    let r = rig(
        vec!["new"],
        vec!["new"],
        Box::new(|reason, _| match reason {
            RefreshReason::Due => RefreshOutcomeSpec::Renewed("new"),
            RefreshReason::Rejected => RefreshOutcomeSpec::Unchanged,
        }),
    );
    let decision = r.gateway.request_access(&request());
    assert_eq!(decision.verdict, nexus_core::policy::Verdict::Allow);
    assert_eq!(*r.log.lock().unwrap(), ["list:new"]);
}

/// The refresher is never asked for an account that is not signed in or is refused before
/// any credential is read.
#[test]
fn a_blocked_call_never_reaches_the_refresher() {
    let r = rig(
        vec!["old"],
        vec!["old"],
        Box::new(|_, _| RefreshOutcomeSpec::Renewed("new")),
    );
    let mut bad = request();
    bad.account = Some("nobody".into());
    assert!(matches!(r.gateway.execute(&bad), Outcome::Blocked(_)));
    assert!(r.reasons.lock().unwrap().is_empty());
    assert!(r.log.lock().unwrap().is_empty());
}
