//! The Nexus MCP server and its upstream client.
//!
//! - [`local`]: who may connect (Host, Origin, bearer token, port).
//! - [`surface`]: the tools an agent sees and what each does.
//! - [`upstream`]: the client that forwards allowed calls to a service.
//! - [`server`]: the HTTP server that ties them together.

pub mod local;
pub mod server;
pub mod surface;
pub mod upstream;
