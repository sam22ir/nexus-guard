//! Nexus v1 core: the account bucket, the rules and the audit trail, with no networking,
//! no MCP server, no UI and no OAuth (those are later milestones).
//!
//! - [`config_dir`]: where the files live, per OS.
//! - [`fsutil`]: the one atomic, private (`0600`) file writer.
//! - [`catalog`]: the services Nexus knows.
//! - [`custom_services`]: services the user added, and the catalog a running server reads.
//! - [`accounts`]: accounts, modes and which account a call means.
//! - [`policy`]: classification and the allow/block decision.
//! - [`audit`]: the decision log.
//! - [`secrets`]: the keychain behind a trait.
//! - [`gateway`]: all of the above in the order the plan requires.

pub mod accounts;
pub mod audit;
pub mod catalog;
pub mod config_dir;
pub mod custom_services;
pub mod fsutil;
pub mod gateway;
pub mod policy;
pub mod secrets;
