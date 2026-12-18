//! The loopback page the browser comes back to.
//!
//! Binds `127.0.0.1` on an ephemeral port and serves exactly one thing: `GET
//! /oauth/callback` carrying the `state` Nexus made. Everything else (another path, another
//! method, a wrong `Host`, a wrong or repeated `state`, a connection that sends nothing or
//! junk) gets a plain refusal and the wait goes on, so a stray request, a browser's
//! `/favicon.ico` or a local process cannot end or poison a sign-in. The first request
//! with the right `state` ends the wait and the listener is dropped at once: one use, and a
//! replay finds the port closed.
//!
//! The pages are fixed text. The code and the state are never echoed, and the provider's
//! `error_description` is never shown.

use std::time::Duration;

use nexus_core::secrets::constant_time_eq;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinSet;
use tokio::time::{Instant, timeout};
use url::Url;

use crate::cancel::CancelHandle;
use crate::error::AuthError;

pub(crate) const CALLBACK_PATH: &str = "/oauth/callback";
const MAX_HEAD_BYTES: usize = 8 * 1024;
const MAX_CODE_CHARS: usize = 4096;

/// What the browser brought back. The code is secret, so no `Debug`.
pub(crate) enum CallbackResult {
    Code(String),
    /// The provider sent `error=…` with the right state (the user said no, usually).
    ProviderError,
}

pub(crate) struct CallbackListener {
    listener: TcpListener,
    port: u16,
}

impl CallbackListener {
    pub async fn bind() -> Result<CallbackListener, AuthError> {
        let busy = || {
            AuthError::Network(
                "Nexus could not open its local sign-in page. Close anything using that port and try again."
                    .to_string(),
            )
        };
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|_| busy())?;
        let port = listener.local_addr().map_err(|_| busy())?.port();
        Ok(CallbackListener { listener, port })
    }

    pub fn redirect_uri(&self) -> String {
        format!("http://127.0.0.1:{}{CALLBACK_PATH}", self.port)
    }

    /// Wait for the one valid callback, until `deadline` or `cancel`. The listener is
    /// closed when this returns, whatever the result.
    pub async fn wait(
        self,
        state: &str,
        deadline: Duration,
        cancel: &CancelHandle,
        read_timeout: Duration,
    ) -> Result<CallbackResult, AuthError> {
        let end = Instant::now() + deadline;
        let mut connections: JoinSet<Option<CallbackResult>> = JoinSet::new();
        loop {
            tokio::select! {
                biased;
                _ = cancel.cancelled() => return Err(AuthError::Cancelled),
                _ = tokio::time::sleep_until(end) => return Err(AuthError::TimedOut),
                Some(done) = connections.join_next() => {
                    if let Ok(Some(result)) = done {
                        return Ok(result);
                    }
                }
                accepted = self.listener.accept() => {
                    if let Ok((stream, _)) = accepted {
                        let state = state.to_string();
                        let port = self.port;
                        connections.spawn(serve(stream, state, port, read_timeout));
                    }
                }
            }
        }
    }
}

/// Handle one connection. `Some` only for the request that carries the right state.
async fn serve(
    mut stream: TcpStream,
    state: String,
    port: u16,
    read_timeout: Duration,
) -> Option<CallbackResult> {
    let head = timeout(read_timeout, read_head(&mut stream)).await.ok()??;
    let verdict = judge(&head, &state, port);
    let (status, text) = match &verdict {
        Verdict::Code(_) => (
            200,
            "Nexus received the sign-in. You can close this tab and go back to Nexus.",
        ),
        Verdict::ProviderError => (
            200,
            "Nexus could not finish the sign-in. You can close this tab and go back to Nexus.",
        ),
        Verdict::WrongState => (400, "This is not the sign-in Nexus is waiting for."),
        Verdict::NotFound => (404, "Not found."),
        Verdict::BadMethod => (405, "Not allowed."),
        Verdict::Bad => (400, "Bad request."),
    };
    let _ = timeout(read_timeout, respond(&mut stream, status, text)).await;
    match verdict {
        Verdict::Code(code) => Some(CallbackResult::Code(code)),
        Verdict::ProviderError => Some(CallbackResult::ProviderError),
        _ => None,
    }
}

/// Read up to the end of the request head (or the byte cap). `None` for a connection that
/// closes first or sends too much.
async fn read_head(stream: &mut TcpStream) -> Option<Vec<u8>> {
    let mut head = Vec::new();
    let mut buf = [0u8; 1024];
    loop {
        let n = stream.read(&mut buf).await.ok()?;
        if n == 0 {
            return None;
        }
        head.extend_from_slice(&buf[..n]);
        if head.windows(4).any(|w| w == b"\r\n\r\n") {
            return Some(head);
        }
        if head.len() > MAX_HEAD_BYTES {
            return None;
        }
    }
}

enum Verdict {
    Code(String),
    ProviderError,
    WrongState,
    NotFound,
    BadMethod,
    Bad,
}

fn judge(head: &[u8], state: &str, port: u16) -> Verdict {
    let Ok(text) = std::str::from_utf8(head) else {
        return Verdict::Bad;
    };
    let mut lines = text.split("\r\n");
    let mut request_line = lines.next().unwrap_or("").split(' ');
    let (method, target, version) = (
        request_line.next().unwrap_or(""),
        request_line.next().unwrap_or(""),
        request_line.next().unwrap_or(""),
    );
    if !version.starts_with("HTTP/1.") || request_line.next().is_some() {
        return Verdict::Bad;
    }
    let host_ok = lines
        .take_while(|line| !line.is_empty())
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| name.trim().eq_ignore_ascii_case("host"))
        .map(|(_, value)| value.trim().to_string())
        .collect::<Vec<_>>();
    if host_ok.len() != 1 || !host_ok[0].eq_ignore_ascii_case(&format!("127.0.0.1:{port}")) {
        return Verdict::Bad;
    }
    if method != "GET" {
        return Verdict::BadMethod;
    }
    if !target.starts_with('/') {
        return Verdict::Bad;
    }
    let Ok(url) = Url::parse(&format!("http://127.0.0.1{target}")) else {
        return Verdict::Bad;
    };
    if url.path() != CALLBACK_PATH {
        return Verdict::NotFound;
    }
    let all = |name: &str| -> Vec<String> {
        url.query_pairs()
            .filter(|(k, _)| k == name)
            .map(|(_, v)| v.into_owned())
            .collect()
    };
    let states = all("state");
    if states.len() != 1 || !constant_time_eq(states[0].as_bytes(), state.as_bytes()) {
        return Verdict::WrongState;
    }
    if !all("error").is_empty() {
        return Verdict::ProviderError;
    }
    match all("code").as_slice() {
        [code] if !code.is_empty() && code.chars().count() <= MAX_CODE_CHARS => {
            Verdict::Code(code.clone())
        }
        _ => Verdict::Bad,
    }
}

async fn respond(stream: &mut TcpStream, status: u16, text: &str) {
    let reason = match status {
        200 => "OK",
        404 => "Not Found",
        405 => "Method Not Allowed",
        _ => "Bad Request",
    };
    let body = format!(
        "<!doctype html><html><head><meta charset=\"utf-8\"><title>Nexus</title></head><body style=\"font-family:sans-serif;padding:3rem\"><h2>{text}</h2></body></html>"
    );
    let response = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\nContent-Security-Policy: default-src 'none'; style-src 'unsafe-inline'\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(response.as_bytes()).await;
    let _ = stream.shutdown().await;
}
