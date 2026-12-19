//! `nexus serve`: the Nexus MCP server, in the foreground.
//!
//! It runs until Ctrl-C or SIGTERM. Normally the login service starts it (see `service`; the
//! panel's Agents and Settings screens set that up), so nobody has to run this by hand.
//! This module never touches the UI.

use std::sync::Arc;

use nexus_auth::TokenRefresher;
use nexus_core::catalog::Catalog;
use nexus_core::config_dir::ConfigPaths;
use nexus_core::gateway::Gateway;
use nexus_core::secrets::KeyringSecretStore;
use nexus_mcp::local::LocalAccess;
use nexus_mcp::server::serve;
use nexus_mcp::upstream::UpstreamProvider;

/// Run the server until Ctrl-C or SIGTERM.
pub fn run_server() -> Result<(), String> {
    let paths = ConfigPaths::from_env().map_err(|e| e.to_string())?;
    let access = LocalAccess::load_or_create(&paths).map_err(|e| e.to_string())?;
    let listener = access.bind().map_err(|e| e.to_string())?;
    listener
        .set_nonblocking(true)
        .map_err(|e| format!("could not set up the listening socket: {e}"))?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| format!("could not start: {e}"))?;
    let provider = UpstreamProvider::new(runtime.handle().clone())?;
    // Renews a sign-in before it expires and once when a service answers 401.
    let refresher = TokenRefresher::new(runtime.handle().clone()).map_err(|e| e.to_string())?;
    let gateway = Arc::new(
        Gateway::new(
            paths,
            Catalog::builtin(),
            KeyringSecretStore::new(),
            provider,
        )
        .with_added_services()
        .with_refresher(refresher),
    );
    let url = access.url();
    let token = access.token().clone();
    runtime.block_on(async move {
        let listener = tokio::net::TcpListener::from_std(listener)
            .map_err(|e| format!("could not use the listening socket: {e}"))?;
        // The token is never printed: agents get it from their config, written by the app.
        println!("nexus: serving MCP at {url} (Ctrl-C to stop)");
        serve(listener, gateway, token, shutdown_signal())
            .await
            .map_err(|e| format!("the server stopped: {e}"))
    })
}

async fn shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = tokio::signal::ctrl_c().await;
}
