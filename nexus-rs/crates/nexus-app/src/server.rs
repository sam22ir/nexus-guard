//! Is the Nexus server up? Reads `local-server.json` (read-only: the panel never creates it)
//! and asks `GET /healthz`, the one route that needs no token.

use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::time::Duration;

use nexus_core::config_dir::ConfigPaths;
use nexus_mcp::local::LocalAccess;

use crate::hidden::Hidden;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServerStatus {
    /// Not looked yet.
    Unknown,
    /// No `local-server.json`: `nexus serve` has never run here.
    NotSetUp,
    /// The file is there but nothing answers on its port.
    Stopped {
        port: u16,
        token: Hidden,
    },
    Running {
        port: u16,
        token: Hidden,
    },
    /// The file exists but cannot be used.
    Unreadable(String),
}

impl ServerStatus {
    pub fn is_running(&self) -> bool {
        matches!(self, ServerStatus::Running { .. })
    }

    pub fn port(&self) -> Option<u16> {
        match self {
            ServerStatus::Running { port, .. } | ServerStatus::Stopped { port, .. } => Some(*port),
            _ => None,
        }
    }

    pub fn token(&self) -> Option<&Hidden> {
        match self {
            ServerStatus::Running { token, .. } | ServerStatus::Stopped { token, .. } => {
                Some(token)
            }
            _ => None,
        }
    }

    /// The address agents are configured with.
    pub fn url(&self) -> Option<String> {
        self.port().map(|p| format!("http://127.0.0.1:{p}/mcp"))
    }
}

pub fn probe(paths: &ConfigPaths, timeout: Duration) -> ServerStatus {
    match LocalAccess::load(paths) {
        Ok(None) => ServerStatus::NotSetUp,
        Err(e) => ServerStatus::Unreadable(e.to_string()),
        Ok(Some(access)) => {
            let port = access.port();
            let token = Hidden::new(access.token().expose());
            if healthz(port, timeout) {
                ServerStatus::Running { port, token }
            } else {
                ServerStatus::Stopped { port, token }
            }
        }
    }
}

/// A plain HTTP/1.1 request over a std socket: no TLS, no extra crates, and nothing here
/// can send the access token.
pub fn healthz(port: u16, timeout: Duration) -> bool {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, timeout) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let request =
        format!("GET /healthz HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut reply = Vec::new();
    let _ = stream.take(4096).read_to_end(&mut reply);
    let reply = String::from_utf8_lossy(&reply);
    reply.starts_with("HTTP/1.1 200") && reply.contains("\"service\":\"nexus-http\"")
}
