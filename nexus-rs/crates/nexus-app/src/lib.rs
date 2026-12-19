//! The `nexus` program: `nexus serve` runs the MCP server and `nexus` opens the control
//! panel. This library holds both, so the panel's logic is tested without a window.
//!
//! - [`model`]: the panel's state and its one `update` function (pure, no I/O).
//! - [`viewmodel`]: what each screen shows, worked out from the model.
//! - [`backend`]: everything that touches the config folder, the keychain, the server and
//!   the sign-in flows, behind one trait.
//! - [`ui`]: the iced windows and widgets.
//! - [`serve`]: `nexus serve`. It never starts the UI.

pub mod agents;
pub mod backend;
pub mod cli;
pub mod connect;
#[cfg(any(test, feature = "demo"))]
pub mod fake;
pub mod guard;
pub mod hidden;
pub mod model;
pub mod prefs;
pub mod serve;
pub mod server;
pub mod service;
pub mod signin;
pub mod ui;
pub mod update;
pub mod viewmodel;

#[cfg(test)]
mod tests;
