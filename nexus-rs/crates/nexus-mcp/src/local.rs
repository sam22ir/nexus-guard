//! Who may talk to the local server: only this computer, never a web page, and only with
//! Nexus's own access token.
//!
//! - [`check_local_request`] is the DNS-rebinding guard, ported from `mcp/local-origin.mjs`:
//!   the `Host` header must name this computer and there must be no `Origin` header.
//! - [`LocalAccess`] is the random port and bearer token made at first run and kept in
//!   `local-server.json` (`0600`) in the config folder. The app reads the same file to write
//!   each agent's config.

use std::fmt;
use std::io;
use std::net::{Ipv4Addr, TcpListener};

use axum::http::{HeaderMap, header};
use nexus_core::config_dir::ConfigPaths;
use nexus_core::fsutil::{atomic_write, create_private_dir_all, random_hex};
use serde::{Deserialize, Serialize};

pub const HOST_REASON: &str = "Nexus only accepts requests addressed to this computer (127.0.0.1).";
pub const ORIGIN_REASON: &str = "Nexus does not accept requests from web pages.";

const ALLOWED_HOSTNAMES: &[&str] = &["127.0.0.1", "localhost", "[::1]"];

/// `host[:port]` or `[v6][:port]` reduced to its host name, lowercase and with IPv6
/// brackets; `None` when the value is not a plain host.
fn hostname_of(raw: &str) -> Option<String> {
    let value = raw.trim().to_lowercase();
    let port_ok = |port: &str| {
        (1..=5).contains(&port.len())
            && port.bytes().all(|b| b.is_ascii_digit())
            && port.parse::<u16>().is_ok()
    };
    if let Some(rest) = value.strip_prefix('[') {
        let (inside, after) = rest.split_once(']')?;
        if inside.is_empty() || inside.contains('[') {
            return None;
        }
        match after {
            "" => {}
            _ => port_ok(after.strip_prefix(':')?).then_some(())?,
        }
        return Some(format!("[{inside}]"));
    }
    // A bare IPv6 literal: more than one colon and no brackets, e.g. `::1`.
    if value.matches(':').count() > 1 {
        return Some(format!("[{value}]"));
    }
    let (host, port) = match value.split_once(':') {
        Some((host, port)) => (host, Some(port)),
        None => (value.as_str(), None),
    };
    if host.is_empty() || port.is_some_and(|p| !port_ok(p)) {
        return None;
    }
    Some(host.to_string())
}

/// Decide whether a request may reach Nexus, before any route runs.
///
/// `Host` must be present, appear once, and name this computer. Any `Origin` header,
/// including `null` or an empty one, means a browser page made the request.
pub fn check_local_request(headers: &HeaderMap) -> Result<(), &'static str> {
    let mut hosts = headers.get_all(header::HOST).iter();
    let (Some(host), None) = (hosts.next(), hosts.next()) else {
        return Err(HOST_REASON);
    };
    let host = host.to_str().map_err(|_| HOST_REASON)?;
    match hostname_of(host) {
        Some(name) if ALLOWED_HOSTNAMES.contains(&name.as_str()) => {}
        _ => return Err(HOST_REASON),
    }
    if headers.contains_key(header::ORIGIN) {
        return Err(ORIGIN_REASON);
    }
    Ok(())
}

/// The bearer token. It prints as `AccessToken([redacted])` and compares in constant time.
#[derive(Clone)]
pub struct AccessToken(String);

impl AccessToken {
    pub fn expose(&self) -> &str {
        &self.0
    }

    /// Does `candidate` equal this token? Takes the same time wherever they differ.
    pub fn matches(&self, candidate: &str) -> bool {
        nexus_core::secrets::constant_time_eq(self.0.as_bytes(), candidate.as_bytes())
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("AccessToken([redacted])")
    }
}

/// Take the token out of an `Authorization: Bearer <token>` header value.
pub fn bearer_of(value: &str) -> Option<&str> {
    let (scheme, token) = value.trim().split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && !token.trim().is_empty()).then(|| token.trim())
}

#[derive(Debug)]
pub enum AccessError {
    Io(io::Error),
    /// `local-server.json` exists but cannot be trusted. It is left alone.
    Damaged(String),
    /// The stored port is taken by something else.
    PortInUse(u16),
}

impl fmt::Display for AccessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            AccessError::Io(e) => {
                write!(f, "Nexus could not read or write its server settings: {e}")
            }
            AccessError::Damaged(why) => write!(
                f,
                "Nexus's server settings file is damaged ({why}). Delete local-server.json in the Nexus folder to make a new one, then reconnect your agents."
            ),
            AccessError::PortInUse(port) => write!(
                f,
                "Port {port}, the one Nexus uses, is taken by another program. Close it, or delete local-server.json in the Nexus folder to pick a new port (agents must then be reconnected)."
            ),
        }
    }
}

impl std::error::Error for AccessError {}

impl From<io::Error> for AccessError {
    fn from(e: io::Error) -> Self {
        AccessError::Io(e)
    }
}

#[derive(Serialize, Deserialize)]
struct AccessFile {
    version: u64,
    port: u16,
    token: String,
}

/// The port and token the server runs with, made at first run and then kept.
#[derive(Clone)]
pub struct LocalAccess {
    port: u16,
    token: AccessToken,
}

impl fmt::Debug for LocalAccess {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "LocalAccess {{ port: {}, token: [redacted] }}",
            self.port
        )
    }
}

/// First-run ports are picked below the OS's own dynamic range (Linux starts at 32768,
/// macOS and Windows at 49152), so a later start does not collide with an outgoing socket.
const PORT_LOW: u16 = 20_000;
const PORT_SPAN: u16 = 12_000;
const TOKEN_BYTES: usize = 32;
const FILE_NAME: &str = "local-server.json";

impl LocalAccess {
    /// Build one from known values (tests, or an app that already read the file).
    pub fn new(port: u16, token: &str) -> Self {
        LocalAccess {
            port,
            token: AccessToken(token.to_string()),
        }
    }

    pub fn path(paths: &ConfigPaths) -> std::path::PathBuf {
        paths.dir().join(FILE_NAME)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn token(&self) -> &AccessToken {
        &self.token
    }

    /// The address an agent is configured with.
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }

    /// Read the settings if they exist; never creates or changes anything. `Ok(None)` means
    /// the server has not run yet. The control panel uses this to show whether the server is
    /// set up, because `load_or_create` would write a new file.
    pub fn load(paths: &ConfigPaths) -> Result<Option<LocalAccess>, AccessError> {
        match std::fs::read_to_string(Self::path(paths)) {
            Ok(text) => Self::parse(&text).map(Some),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    fn parse(text: &str) -> Result<LocalAccess, AccessError> {
        let file: AccessFile = serde_json::from_str(text)
            .map_err(|e| AccessError::Damaged(format!("not valid JSON: {e}")))?;
        if file.port < 1024 {
            return Err(AccessError::Damaged("the port is not usable".into()));
        }
        if file.token.len() < 32 || !file.token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(AccessError::Damaged("the token is not usable".into()));
        }
        Ok(LocalAccess {
            port: file.port,
            token: AccessToken(file.token),
        })
    }

    /// Read the settings, or make them on the first run: a random free port and a random
    /// token, written `0600`. A settings file that is damaged is never overwritten.
    pub fn load_or_create(paths: &ConfigPaths) -> Result<LocalAccess, AccessError> {
        let path = Self::path(paths);
        match std::fs::read_to_string(&path) {
            Ok(text) => Self::parse(&text),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                create_private_dir_all(&paths.dir())?;
                let port = free_port()?;
                let token = random_hex(TOKEN_BYTES)?;
                let file = AccessFile {
                    version: 1,
                    port,
                    token: token.clone(),
                };
                let bytes = serde_json::to_vec_pretty(&file).map_err(io::Error::other)?;
                atomic_write(&path, &bytes)?;
                Ok(LocalAccess {
                    port,
                    token: AccessToken(token),
                })
            }
            Err(e) => Err(e.into()),
        }
    }

    /// Bind the stored port on 127.0.0.1 and nowhere else.
    pub fn bind(&self) -> Result<TcpListener, AccessError> {
        TcpListener::bind((Ipv4Addr::LOCALHOST, self.port)).map_err(|e| {
            if e.kind() == io::ErrorKind::AddrInUse {
                AccessError::PortInUse(self.port)
            } else {
                e.into()
            }
        })
    }
}

/// A random port in the first-run range that nothing is listening on right now.
fn free_port() -> io::Result<u16> {
    for _ in 0..200 {
        let n = u16::from_str_radix(&random_hex(2)?, 16).map_err(io::Error::other)?;
        let port = PORT_LOW + n % PORT_SPAN;
        if TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok() {
            return Ok(port);
        }
    }
    Err(io::Error::other("no free port found for the Nexus server"))
}
