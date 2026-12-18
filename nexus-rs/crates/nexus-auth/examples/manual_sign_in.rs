//! A command-line harness for the M3 manual checks (`docs/m3-manual-test.md`). It signs a
//! real account in, shows what was stored, forces a refresh, and lists a service's tools
//! through the same upstream client `nexus serve` uses. It is a stand-in for the M4
//! screens, not part of the product.
//!
//! Safety: it refuses to run unless `NEXUS_CONFIG_DIR` is set (so it never touches the real
//! Nexus folder) and it keeps credentials in its own keychain service
//! (`com.nexusguard.m3-manual-test`). It prints addresses, names, expiry times and tool
//! names, never a token, code or verifier.
//!
//! ```text
//! NEXUS_CONFIG_DIR=/tmp/nexus-m3 cargo run -p nexus-auth --example manual_sign_in -- <command>
//!   sign-in <service> <label>   browser sign-in (any service in the catalog except github)
//!   device <label>              GitHub device code (needs NEXUS_GITHUB_CLIENT_ID)
//!   list                        accounts, mode, token expiry, whether it can refresh
//!   refresh <service> <label>   force a refresh now
//!   tools <service> <label>     the service's live tool list, checked against the allowlists
//!   remove <service> <label>    delete the account and its keychain entry
//! ```

use std::process::ExitCode;
use std::time::Duration;

use nexus_auth::{
    AccountTarget, AuthClient, SignInKind, TokenRefresher, TokenSet, finish_sign_in,
    github_client_id, now_secs, sign_in_kind,
};
use nexus_core::accounts::AccountStore;
use nexus_core::catalog::{Catalog, NativeProvider, Service, ServiceKind};
use nexus_core::config_dir::ConfigPaths;
use nexus_core::gateway::{
    CredentialRefresher, Provider, RefreshOutcome, RefreshReason, RefreshRequest,
};
use nexus_core::policy::ToolKind;
use nexus_core::secrets::{KeyringSecretStore, SecretStore, secret_key};
use nexus_mcp::upstream::UpstreamProvider;
use tokio::runtime::Runtime;

const KEYCHAIN_SERVICE: &str = "com.nexusguard.m3-manual-test";
const WAIT: Duration = Duration::from_secs(600);

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("manual_sign_in: {message}");
            ExitCode::FAILURE
        }
    }
}

fn need_service<'a>(catalog: &'a Catalog, id: &str) -> Result<&'a Service, String> {
    catalog
        .get(id)
        .ok_or_else(|| format!("'{id}' is not a service Nexus knows"))
}

fn run() -> Result<(), String> {
    if std::env::var_os("NEXUS_CONFIG_DIR").is_none() {
        return Err("set NEXUS_CONFIG_DIR to an empty folder first (for example /tmp/nexus-m3), so this test never touches your real Nexus accounts".into());
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let paths = ConfigPaths::from_env().map_err(|e| e.to_string())?;
    let catalog = Catalog::builtin();
    let keychain = KeyringSecretStore::with_service(KEYCHAIN_SERVICE);
    let runtime = Runtime::new().map_err(|e| e.to_string())?;
    let mut store = AccountStore::open(&paths).map_err(|e| e.to_string())?;

    match args.as_slice() {
        ["sign-in", service, label] => {
            let service = need_service(&catalog, service)?;
            if sign_in_kind(service) != Some(SignInKind::Browser) {
                return Err(format!("{} does not use a browser sign-in", service.name));
            }
            store.check_new(&catalog, &service.id, label).map_err(|e| e.to_string())?;
            let client = AuthClient::new().map_err(|e| e.to_string())?;
            let signed_in = runtime.block_on(async {
                let sign_in = client.begin_sign_in(service).await.map_err(|e| e.to_string())?;
                println!("Open this address in your browser, sign in, and approve:\n\n{}\n", sign_in.authorization_url());
                println!("Waiting up to 10 minutes (Ctrl-C cancels)...");
                let cancel = sign_in.cancel_handle();
                tokio::spawn(async move {
                    let _ = tokio::signal::ctrl_c().await;
                    cancel.cancel();
                });
                sign_in.wait(WAIT).await.map_err(|e| e.to_string())
            })?;
            let account = finish_sign_in(&mut store, &catalog, &keychain, signed_in, AccountTarget::New { label })
                .map_err(|e| e.to_string())?;
            println!("Signed in: {}/{} (id {})", account.service, account.label, account.id);
            describe(&keychain, &account.service, &account.id);
        }
        ["device", label] => {
            let service = need_service(&catalog, "github")?;
            let client_id = github_client_id().ok_or("set NEXUS_GITHUB_CLIENT_ID to the Nexus GitHub App's client id")?;
            store.check_new(&catalog, "github", label).map_err(|e| e.to_string())?;
            let client = AuthClient::new().map_err(|e| e.to_string())?;
            let signed_in = runtime.block_on(async {
                let sign_in = client.begin_device_sign_in(service, &client_id).await.map_err(|e| e.to_string())?;
                println!("Go to {}\nand type the code: {}\n", sign_in.verification_uri(), sign_in.user_code());
                println!("Waiting up to {} seconds (Ctrl-C cancels)...", sign_in.expires_in_secs());
                let cancel = sign_in.cancel_handle();
                tokio::spawn(async move {
                    let _ = tokio::signal::ctrl_c().await;
                    cancel.cancel();
                });
                sign_in.wait().await.map_err(|e| e.to_string())
            })?;
            let account = finish_sign_in(&mut store, &catalog, &keychain, signed_in, AccountTarget::New { label })
                .map_err(|e| e.to_string())?;
            println!("Signed in: {}/{} (id {})", account.service, account.label, account.id);
            describe(&keychain, &account.service, &account.id);
        }
        ["list"] => {
            if store.accounts().is_empty() {
                println!("No accounts in {}", paths.dir().display());
            }
            for a in store.accounts() {
                println!("{}/{}  mode={}  id={}", a.service, a.label, a.mode.as_str(), a.id);
                describe(&keychain, &a.service, &a.id);
            }
        }
        ["refresh", service, label] => {
            let service = need_service(&catalog, service)?;
            let account = store.resolve(&catalog, &service.id, Some(label)).map_err(|e| e.to_string())?;
            let key = secret_key(&account.service, &account.id);
            let current = keychain.get(&key).map_err(|e| e.to_string())?.ok_or("no saved sign-in for that account")?;
            let refresher = TokenRefresher::new(runtime.handle().clone()).map_err(|e| e.to_string())?;
            let outcome = refresher.refresh(&RefreshRequest {
                service,
                key: &key,
                secrets: &keychain,
                current: &current,
                reason: RefreshReason::Rejected,
            });
            match outcome {
                RefreshOutcome::Renewed(_) => println!("Refreshed and saved."),
                RefreshOutcome::Unchanged => println!("Nothing to refresh: this sign-in has no refresh token."),
                RefreshOutcome::Revoked => println!("The provider refused the refresh token: sign in again."),
                RefreshOutcome::Failed(why) => println!("Could not refresh just now: {why}"),
            }
            describe(&keychain, &account.service, &account.id);
        }
        ["tools", service, label] => {
            let service = need_service(&catalog, service)?;
            let account = store.resolve(&catalog, &service.id, Some(label)).map_err(|e| e.to_string())?;
            let key = secret_key(&account.service, &account.id);
            let credential = keychain.get(&key).map_err(|e| e.to_string())?.ok_or("no saved sign-in for that account")?;
            let provider = UpstreamProvider::new(runtime.handle().clone())?;
            // Called from this thread, outside the runtime, as `block_on` requires.
            let tools = provider.list_tools(service, &credential).map_err(|e| format!("{e:?}"))?;
            println!("{} offers {} tools.", service.name, tools.len());
            for t in &tools {
                let kind = match t.kind {
                    ToolKind::Read => "read",
                    ToolKind::Write => "write",
                    ToolKind::Destructive => "destructive/unlabelled",
                };
                println!("  {:<40} {kind}", t.name);
            }
            if let ServiceKind::Native(native) = &service.kind {
                compare_allowlist(*native, &tools.iter().map(|t| t.name.as_str()).collect::<Vec<_>>());
            }
        }
        ["remove", service, label] => {
            let service = need_service(&catalog, service)?;
            store.remove(&keychain, &service.id, label).map_err(|e| e.to_string())?;
            println!("Removed {}/{} and its keychain entry (revoke the app at the provider too).", service.id, label);
        }
        _ => return Err("usage: sign-in <service> <label> | device <label> | list | refresh <service> <label> | tools <service> <label> | remove <service> <label>".into()),
    }
    Ok(())
}

/// What is stored for an account, without any secret.
fn describe(keychain: &dyn SecretStore, service: &str, id: &str) {
    let Some(secret) = keychain.get(&secret_key(service, id)).ok().flatten() else {
        println!("  no saved sign-in");
        return;
    };
    match TokenSet::from_secret(&secret) {
        Some(tokens) => {
            let expiry = match tokens.expires_at() {
                Some(at) if at > now_secs() => format!("expires in {} s", at - now_secs()),
                Some(_) => "expired".to_string(),
                None => "no expiry given".to_string(),
            };
            println!(
                "  token record: {expiry}; refresh token: {}; scope: {}; token endpoint: {}",
                if tokens.can_refresh() { "yes" } else { "no" },
                tokens.scope().unwrap_or("(none given)"),
                tokens.token_endpoint()
            );
        }
        None => println!("  saved sign-in is not a token record"),
    }
}

fn compare_allowlist(native: NativeProvider, offered: &[&str]) {
    let allowlist = native.read_tools();
    let missing: Vec<&&str> = allowlist.iter().filter(|a| !offered.contains(a)).collect();
    println!(
        "\nAllowlist check ({} entries): {} of them are offered{}",
        allowlist.len(),
        allowlist.len() - missing.len(),
        if missing.is_empty() {
            "."
        } else {
            ", these are NOT offered (stale names, harmless but worth fixing):"
        }
    );
    for name in missing {
        println!("  {name}");
    }
}
