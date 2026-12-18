//! The iced control panel: windows, widgets and the glue that runs the model's effects.
//!
//! Software rendering only (tiny-skia); there is no GPU path. Everything the user can
//! change goes through [`crate::model::update`].

mod app;
pub mod style;
#[cfg(feature = "demo")]
mod tour;
pub mod view;

use std::sync::Arc;

use nexus_auth::github_client_id;
use nexus_core::config_dir::ConfigPaths;
use nexus_core::secrets::KeyringSecretStore;

use crate::agents::AgentEnv;
use crate::backend::{Backend, Parts, RealBackend, SystemClock, SystemOpener};
use crate::cli::PanelOptions;
use crate::signin::RealSignIn;

/// Open the control panel and run until the window closes.
pub fn run(options: PanelOptions) -> Result<(), String> {
    let backend = build_backend(&options)?;
    app::run(backend, options).map_err(|e| format!("the window could not open: {e}"))
}

fn build_backend(options: &PanelOptions) -> Result<Arc<dyn Backend>, String> {
    #[cfg(feature = "demo")]
    if options.demo {
        return demo_backend();
    }
    let _ = options;
    let paths = ConfigPaths::from_env().map_err(|e| e.to_string())?;
    let github = github_client_id();
    let signin = RealSignIn::new(github.clone()).map_err(|e| e.to_string())?;
    Ok(Arc::new(RealBackend::new(Parts {
        paths,
        secrets: Arc::new(KeyringSecretStore::new()),
        signin: Arc::new(signin),
        opener: Arc::new(SystemOpener),
        clock: Arc::new(SystemClock),
        agents: AgentEnv::from_process(),
        github_ready: github.is_some(),
    })))
}

/// `--demo`: an in-memory keychain and a pretend provider, with sample data in the config
/// folder. It refuses to run unless `NEXUS_CONFIG_DIR` names a folder, so a stray run can
/// never write sample accounts into the real one.
#[cfg(feature = "demo")]
fn demo_backend() -> Result<Arc<dyn Backend>, String> {
    use crate::fake::{FakeSignIn, NoOpener, Outcome, seed_demo_data};
    use nexus_core::secrets::MemorySecretStore;
    use std::time::Duration;

    if std::env::var_os("NEXUS_CONFIG_DIR").is_none_or(|v| v.is_empty()) {
        return Err(
            "--demo needs NEXUS_CONFIG_DIR to name a folder (it writes sample data there)."
                .to_string(),
        );
    }
    let paths = ConfigPaths::from_env().map_err(|e| e.to_string())?;
    let secrets = MemorySecretStore::new();
    seed_demo_data(&paths, &secrets)?;
    Ok(Arc::new(RealBackend::new(Parts {
        paths,
        secrets: Arc::new(secrets),
        signin: Arc::new(FakeSignIn::new(Outcome::Succeed {
            after: Duration::from_secs(8),
        })),
        opener: Arc::new(NoOpener),
        clock: Arc::new(SystemClock),
        agents: AgentEnv::from_process(),
        github_ready: true,
    })))
}
