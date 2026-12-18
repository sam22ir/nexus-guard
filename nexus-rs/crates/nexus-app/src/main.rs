//! `nexus serve`: the Nexus MCP server, in the foreground.
//!
//! Registering it as a login service is a later milestone; for now it runs until Ctrl-C or
//! SIGTERM. The control panel will be the program's other mode.

use std::process::ExitCode;
use std::sync::Arc;

use nexus_auth::TokenRefresher;
use nexus_core::catalog::Catalog;
use nexus_core::config_dir::ConfigPaths;
use nexus_core::gateway::Gateway;
use nexus_core::secrets::KeyringSecretStore;
use nexus_mcp::local::LocalAccess;
use nexus_mcp::server::serve;
use nexus_mcp::upstream::UpstreamProvider;

const USAGE: &str = "usage: nexus serve\n\n  serve   run the Nexus MCP server on this computer (127.0.0.1) until stopped";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["serve"] => match run_server() {
            Ok(()) => ExitCode::SUCCESS,
            Err(message) => {
                eprintln!("nexus: {message}");
                ExitCode::FAILURE
            }
        },
        ["--help" | "-h" | "help"] => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn run_server() -> Result<(), String> {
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
