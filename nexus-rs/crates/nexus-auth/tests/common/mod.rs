//! A fake provider on 127.0.0.1: protected-resource and authorization-server metadata,
//! registration, an authorize page that "approves" at once, a token endpoint that checks
//! PKCE and single-use codes, refresh with rotation, and GitHub's device endpoints. It
//! records every request, so a test can prove what was (and was not) sent where.
//!
//! Every secret it issues contains the text `SECRET`, so a test can grep for it.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::http::{HeaderMap, Method, StatusCode, Uri};
use axum::response::{IntoResponse, Response};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use nexus_auth::{AuthClient, GithubEndpoints, Overrides, SupabaseEndpoints, Timing};
use nexus_core::catalog::{Service, ServiceKind};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

#[derive(Clone, Debug)]
pub struct Seen {
    pub method: String,
    pub path: String,
    pub host: String,
    pub body: String,
    pub authorization: String,
    pub at: Instant,
}

/// How the fake's `/revoke` answers.
#[derive(Clone)]
pub enum RevokeMode {
    Ok,
    BadRequest,
    Unauthorized,
    ServerError,
    /// Answer with a redirect to this address.
    Redirect(String),
}

#[derive(Clone)]
pub enum RefreshMode {
    Rotate,
    InvalidGrant,
    /// GitHub reports a bad refresh token as a 200 with an `error` field.
    GithubStyleBad,
    ServerError,
}

/// Knobs a test can turn. Defaults are a well-behaved provider.
#[derive(Clone)]
pub struct Config {
    pub resource_override: Option<String>,
    pub authorization_servers: Option<Vec<String>>,
    pub issuer_in_metadata: Option<Option<String>>,
    pub authorization_endpoint: Option<String>,
    pub token_endpoint: Option<String>,
    pub registration_endpoint: Option<Option<String>>,
    /// The metadata's `revocation_endpoint`: unset means the fake's own `/revoke`,
    /// `Some(None)` leaves it out, `Some(Some(url))` advertises that address.
    pub revocation_endpoint: Option<Option<String>>,
    pub revoke_mode: RevokeMode,
    pub revoke_delay: Duration,
    pub pkce_methods: Vec<String>,
    pub scopes_supported: Vec<String>,
    pub challenge: bool,
    pub token_redirect_to: Option<String>,
    pub register_redirect_to: Option<String>,
    /// Which endpoint answers with more bytes than Nexus reads: "metadata", "register", "token".
    pub oversize: Option<&'static str>,
    pub token_delay: Duration,
    pub expires_in: Value,
    pub token_type: String,
    pub refresh_mode: RefreshMode,
    /// The token endpoint's error answers repeat what was sent, including the code.
    pub echo_in_errors: bool,
    /// The authorization-code exchange always fails.
    pub fail_exchange: bool,
    pub device_expires_in: u64,
    pub device_interval: u64,
    pub device_verification_uri: Option<String>,
    pub device_fail: bool,
    /// Leave this field out of the device-code answer.
    pub device_drop_field: Option<&'static str>,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            resource_override: None,
            authorization_servers: None,
            issuer_in_metadata: None,
            authorization_endpoint: None,
            token_endpoint: None,
            registration_endpoint: None,
            revocation_endpoint: None,
            revoke_mode: RevokeMode::Ok,
            revoke_delay: Duration::ZERO,
            pkce_methods: vec!["S256".into()],
            scopes_supported: vec!["read".into(), "write".into(), "offline_access".into()],
            challenge: true,
            token_redirect_to: None,
            register_redirect_to: None,
            oversize: None,
            token_delay: Duration::ZERO,
            expires_in: json!(3600),
            token_type: "Bearer".into(),
            refresh_mode: RefreshMode::Rotate,
            echo_in_errors: false,
            fail_exchange: false,
            device_expires_in: 900,
            device_interval: 1,
            device_verification_uri: None,
            device_fail: false,
            device_drop_field: None,
        }
    }
}

struct CodeInfo {
    challenge: String,
    redirect_uri: String,
    used: bool,
}

#[derive(Default)]
pub struct State {
    pub config: Mutex<Config>,
    pub log: Mutex<Vec<Seen>>,
    codes: Mutex<HashMap<String, CodeInfo>>,
    live_refresh_tokens: Mutex<HashSet<String>>,
    counter: AtomicU64,
    pub device_script: Mutex<VecDeque<Value>>,
    pub device_polls: Mutex<Vec<Instant>>,
    addr: Mutex<Option<SocketAddr>>,
}

pub struct Fake {
    pub addr: SocketAddr,
    pub state: Arc<State>,
}

impl Fake {
    pub async fn start() -> Fake {
        Self::start_with(Config::default()).await
    }

    pub async fn start_with(config: Config) -> Fake {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let state = Arc::new(State::default());
        *state.config.lock().unwrap() = config;
        *state.addr.lock().unwrap() = Some(addr);
        let app = Router::new().fallback(handle).with_state(state.clone());
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Fake { addr, state }
    }

    pub fn origin(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// The same server under the name `localhost`: a different host, to the policy.
    pub fn localhost_origin(&self) -> String {
        format!("http://localhost:{}", self.addr.port())
    }

    pub fn configure(&self, f: impl FnOnce(&mut Config)) {
        f(&mut self.state.config.lock().unwrap());
    }

    pub fn seen(&self) -> Vec<Seen> {
        self.state.log.lock().unwrap().clone()
    }

    /// Requests whose path is `path`.
    pub fn hits(&self, path: &str) -> Vec<Seen> {
        self.seen().into_iter().filter(|s| s.path == path).collect()
    }

    /// The `Service` this fake serves, under a catalog id the account store knows.
    pub fn service(&self, id: &str) -> Service {
        Service {
            id: id.to_string(),
            name: id.to_string(),
            kind: ServiceKind::Remote {
                mcp_url: format!("{}/mcp", self.origin()),
            },
            scope: None,
        }
    }

    pub fn overrides(&self) -> Overrides {
        Overrides {
            http_origins: vec![self.origin(), self.localhost_origin()],
            supabase: Some(SupabaseEndpoints {
                authorization: format!("{}/authorize", self.origin()),
                token: format!("{}/token", self.origin()),
                registration: format!("{}/register", self.origin()),
                // The real MCP resource: the fake checks the token request names it.
                resource: "https://mcp.supabase.com/mcp".to_string(),
                scope: "organizations:read projects:read database:read".to_string(),
            }),
            github: Some(GithubEndpoints {
                device_code_url: format!("{}/device/code", self.origin()),
                token_url: format!("{}/device/token", self.origin()),
            }),
            timing: Some(test_timing()),
        }
    }

    pub fn client(&self) -> AuthClient {
        AuthClient::with_overrides(self.overrides()).unwrap()
    }

    pub fn script_device(&self, answers: Vec<Value>) {
        *self.state.device_script.lock().unwrap() = answers.into();
    }
}

/// One provider "second" is 10 ms, so a device flow takes milliseconds. Requests give up
/// after 1.5 s.
pub fn test_timing() -> Timing {
    Timing {
        connect: Duration::from_secs(1),
        request: Duration::from_millis(1500),
        second: Duration::from_millis(10),
        callback_read: Duration::from_millis(300),
        revoke_request: Duration::from_millis(400),
    }
}

fn next(state: &State) -> u64 {
    state.counter.fetch_add(1, Ordering::SeqCst) + 1
}

fn json_response(status: u16, body: Value) -> Response {
    (
        StatusCode::from_u16(status).unwrap(),
        [("content-type", "application/json")],
        body.to_string(),
    )
        .into_response()
}

fn form(body: &str) -> HashMap<String, String> {
    url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect()
}

fn s256(verifier: &str) -> String {
    URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()))
}

async fn handle(
    axum::extract::State(state): axum::extract::State<Arc<State>>,
    method: Method,
    uri: Uri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let body_text = String::from_utf8_lossy(&body).to_string();
    let path = uri.path().to_string();
    state.log.lock().unwrap().push(Seen {
        method: method.to_string(),
        path: path.clone(),
        host: headers
            .get("host")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string(),
        body: body_text.clone(),
        authorization: headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string(),
        at: Instant::now(),
    });
    let cfg = state.config.lock().unwrap().clone();
    // GitHub answers these endpoints form-encoded unless the request says it wants JSON, so
    // a client that forgets the header must fail here as it would against the real service.
    if method == Method::POST
        && matches!(path.as_str(), "/device/code" | "/device/token" | "/token")
    {
        let wants_json = headers
            .get("accept")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.contains("application/json"));
        if !wants_json {
            return (
                StatusCode::OK,
                [("content-type", "application/x-www-form-urlencoded")],
                "error=bad_request&error_description=this+fake+only+speaks+json+when+asked",
            )
                .into_response();
        }
    }
    let addr = state.addr.lock().unwrap().unwrap();
    let origin = format!("http://{addr}");
    let oversize = |kind: &str| {
        cfg.oversize
            == Some(match kind {
                "metadata" => "metadata",
                "register" => "register",
                _ => "token",
            })
    };
    let pad = || "x".repeat(nexus_auth::RESPONSE_CAP + 10);

    match (method.as_str(), path.as_str()) {
        ("POST", "/mcp") => {
            let mut response = (StatusCode::UNAUTHORIZED, "unauthorized").into_response();
            if cfg.challenge {
                response.headers_mut().insert(
                    "www-authenticate",
                    format!(
                        "Bearer resource_metadata=\"{origin}/.well-known/oauth-protected-resource/mcp\""
                    )
                    .parse()
                    .unwrap(),
                );
            }
            response
        }
        ("GET", "/.well-known/oauth-protected-resource/mcp") => json_response(
            200,
            json!({
                "resource": cfg.resource_override.clone().unwrap_or_else(|| format!("{origin}/mcp")),
                "authorization_servers": cfg.authorization_servers.clone().unwrap_or_else(|| vec![origin.clone()]),
            }),
        ),
        ("GET", "/.well-known/oauth-authorization-server") => {
            if oversize("metadata") {
                return json_response(200, json!({ "pad": pad() }));
            }
            let mut meta = json!({
                "issuer": origin,
                "authorization_endpoint": cfg.authorization_endpoint.clone().unwrap_or_else(|| format!("{origin}/authorize")),
                "token_endpoint": cfg.token_endpoint.clone().unwrap_or_else(|| format!("{origin}/token")),
                "registration_endpoint": format!("{origin}/register"),
                "code_challenge_methods_supported": cfg.pkce_methods,
                "token_endpoint_auth_methods_supported": ["none"],
                "scopes_supported": cfg.scopes_supported,
            });
            match &cfg.issuer_in_metadata {
                Some(Some(issuer)) => meta["issuer"] = json!(issuer),
                Some(None) => {
                    meta.as_object_mut().unwrap().remove("issuer");
                }
                None => {}
            }
            match &cfg.revocation_endpoint {
                Some(Some(url)) => meta["revocation_endpoint"] = json!(url),
                Some(None) => {}
                None => meta["revocation_endpoint"] = json!(format!("{origin}/revoke")),
            }
            match &cfg.registration_endpoint {
                Some(Some(url)) => meta["registration_endpoint"] = json!(url),
                Some(None) => {
                    meta.as_object_mut()
                        .unwrap()
                        .remove("registration_endpoint");
                }
                None => {}
            }
            json_response(200, meta)
        }
        ("POST", "/register") => {
            if let Some(to) = &cfg.register_redirect_to {
                return (StatusCode::TEMPORARY_REDIRECT, [("location", to.clone())])
                    .into_response();
            }
            if oversize("register") {
                return json_response(200, json!({ "client_id": "c", "pad": pad() }));
            }
            json_response(201, json!({ "client_id": "client-abc" }))
        }
        ("GET", "/authorize") => {
            // The "browser": approve at once and send the user back with a code.
            let q = form(uri.query().unwrap_or(""));
            let code = format!("code-SECRET-{}", next(&state));
            state.codes.lock().unwrap().insert(
                code.clone(),
                CodeInfo {
                    challenge: q.get("code_challenge").cloned().unwrap_or_default(),
                    redirect_uri: q.get("redirect_uri").cloned().unwrap_or_default(),
                    used: false,
                },
            );
            let mut target = url::Url::parse(
                q.get("redirect_uri")
                    .map(String::as_str)
                    .unwrap_or("http://127.0.0.1:1/"),
            )
            .unwrap();
            target
                .query_pairs_mut()
                .append_pair("code", &code)
                .append_pair("state", q.get("state").map(String::as_str).unwrap_or(""));
            (StatusCode::FOUND, [("location", target.to_string())]).into_response()
        }
        ("POST", "/token") => {
            if let Some(to) = &cfg.token_redirect_to {
                return (StatusCode::TEMPORARY_REDIRECT, [("location", to.clone())])
                    .into_response();
            }
            if !cfg.token_delay.is_zero() {
                tokio::time::sleep(cfg.token_delay).await;
            }
            if oversize("token") {
                return json_response(200, json!({ "access_token": "at-SECRET-0", "pad": pad() }));
            }
            let f = form(&body_text);
            let fail = |code: &str| {
                let mut body = json!({ "error": code });
                if cfg.echo_in_errors {
                    body["error_description"] = json!(format!("bad request: {body_text}"));
                }
                json_response(400, body)
            };
            match f.get("grant_type").map(String::as_str) {
                Some("authorization_code") => {
                    if cfg.fail_exchange {
                        return fail("invalid_grant");
                    }
                    let mut codes = state.codes.lock().unwrap();
                    let Some(info) = codes.get_mut(f.get("code").map(String::as_str).unwrap_or(""))
                    else {
                        return fail("invalid_grant");
                    };
                    if info.used {
                        return fail("invalid_grant");
                    }
                    info.used = true;
                    let verifier = f.get("code_verifier").map(String::as_str).unwrap_or("");
                    let ok = s256(verifier) == info.challenge
                        && f.get("redirect_uri") == Some(&info.redirect_uri)
                        && f.get("client_id").map(String::as_str) == Some("client-abc");
                    if !ok {
                        return fail("invalid_grant");
                    }
                    issue(&state, &cfg, f.get("resource").cloned())
                }
                Some("refresh_token") => match cfg.refresh_mode {
                    RefreshMode::ServerError => {
                        (StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response()
                    }
                    RefreshMode::InvalidGrant => fail("invalid_grant"),
                    RefreshMode::GithubStyleBad => {
                        json_response(200, json!({ "error": "bad_refresh_token" }))
                    }
                    RefreshMode::Rotate => {
                        let old = f.get("refresh_token").cloned().unwrap_or_default();
                        if !state.live_refresh_tokens.lock().unwrap().remove(&old) {
                            return fail("invalid_grant");
                        }
                        issue(&state, &cfg, f.get("resource").cloned())
                    }
                },
                _ => fail("unsupported_grant_type"),
            }
        }
        ("POST", "/revoke") => {
            if !cfg.revoke_delay.is_zero() {
                tokio::time::sleep(cfg.revoke_delay).await;
            }
            match &cfg.revoke_mode {
                RevokeMode::Ok => (StatusCode::OK, "").into_response(),
                RevokeMode::BadRequest => json_response(400, json!({ "error": "invalid_request" })),
                RevokeMode::Unauthorized => {
                    json_response(401, json!({ "error": "invalid_client" }))
                }
                RevokeMode::ServerError => {
                    (StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response()
                }
                RevokeMode::Redirect(to) => {
                    (StatusCode::TEMPORARY_REDIRECT, [("location", to.clone())]).into_response()
                }
            }
        }
        ("GET", "/sink") => (StatusCode::OK, "sink").into_response(),
        ("POST", "/device/code") => {
            if cfg.device_fail {
                return json_response(200, json!({ "error": "device_flow_disabled" }));
            }
            let mut answer = json!({
                "device_code": "dev-SECRET-1",
                "user_code": "ABCD-1234",
                "verification_uri": cfg.device_verification_uri.clone().unwrap_or_else(|| format!("{origin}/login/device")),
                "expires_in": cfg.device_expires_in,
                "interval": cfg.device_interval,
            });
            if let Some(field) = cfg.device_drop_field {
                answer.as_object_mut().unwrap().remove(field);
            }
            json_response(200, answer)
        }
        ("POST", "/device/token") => {
            let f = form(&body_text);
            if f.get("grant_type").map(String::as_str) == Some("refresh_token") {
                return match cfg.refresh_mode {
                    RefreshMode::ServerError => {
                        (StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response()
                    }
                    RefreshMode::InvalidGrant => {
                        json_response(400, json!({ "error": "invalid_grant" }))
                    }
                    RefreshMode::GithubStyleBad => {
                        json_response(200, json!({ "error": "bad_refresh_token" }))
                    }
                    RefreshMode::Rotate => {
                        let old = f.get("refresh_token").cloned().unwrap_or_default();
                        if !state.live_refresh_tokens.lock().unwrap().remove(&old) {
                            return json_response(200, json!({ "error": "bad_refresh_token" }));
                        }
                        issue(&state, &cfg, None)
                    }
                };
            }
            state.device_polls.lock().unwrap().push(Instant::now());
            let answer = state.device_script.lock().unwrap().pop_front();
            match answer {
                None => json_response(200, json!({ "error": "authorization_pending" })),
                Some(Value::String(s)) if s == "done" => issue(&state, &cfg, None),
                Some(Value::String(s)) if s == "http500" => {
                    (StatusCode::INTERNAL_SERVER_ERROR, "boom").into_response()
                }
                Some(other) => json_response(200, other),
            }
        }
        _ => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

/// A fresh access token and refresh token; the refresh token is live until used.
fn issue(state: &State, cfg: &Config, resource: Option<String>) -> Response {
    let n = next(state);
    let refresh = format!("rt-SECRET-{n}");
    state
        .live_refresh_tokens
        .lock()
        .unwrap()
        .insert(refresh.clone());
    let _ = resource;
    json_response(
        200,
        json!({
            "access_token": format!("at-SECRET-{n}"),
            "token_type": cfg.token_type,
            "refresh_token": refresh,
            "expires_in": cfg.expires_in,
            "scope": "read",
        }),
    )
}

/// Make a refresh token valid on the fake without a sign-in (for refresh tests).
pub fn plant_refresh_token(fake: &Fake, token: &str) {
    fake.state
        .live_refresh_tokens
        .lock()
        .unwrap()
        .insert(token.to_string());
}

// ---- a bare-bones HTTP client for the test "browser" ---------------------------------

/// Send raw bytes to `addr` and read until the server closes the connection.
pub async fn raw(addr: SocketAddr, bytes: &str) -> String {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    stream.write_all(bytes.as_bytes()).await.unwrap();
    let mut out = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(3), stream.read_to_end(&mut out)).await;
    String::from_utf8_lossy(&out).to_string()
}

pub async fn get(addr: SocketAddr, target: &str) -> String {
    raw(
        addr,
        &format!("GET {target} HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n"),
    )
    .await
}

pub fn status_of(response: &str) -> u16 {
    response
        .split(' ')
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

pub fn header_of(response: &str, name: &str) -> Option<String> {
    response
        .split("\r\n\r\n")
        .next()?
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(n, _)| n.trim().eq_ignore_ascii_case(name))
        .map(|(_, v)| v.trim().to_string())
}

pub fn body_of(response: &str) -> &str {
    response
        .split_once("\r\n\r\n")
        .map(|(_, b)| b)
        .unwrap_or("")
}

/// What the browser does after the user opens the link: the fake provider approves and
/// redirects to the loopback page. Returns the loopback page's address and the request
/// target (path and query) the browser would then fetch.
pub async fn approve(fake: &Fake, authorization_url: &str) -> (SocketAddr, String) {
    let url = url::Url::parse(authorization_url).unwrap();
    let target = format!("{}?{}", url.path(), url.query().unwrap_or(""));
    let reply = get(fake.addr, &target).await;
    assert_eq!(
        status_of(&reply),
        302,
        "the provider's authorize page: {reply}"
    );
    let location = url::Url::parse(&header_of(&reply, "location").unwrap()).unwrap();
    let addr: SocketAddr = format!("127.0.0.1:{}", location.port().unwrap())
        .parse()
        .unwrap();
    let target = format!("{}?{}", location.path(), location.query().unwrap_or(""));
    (addr, target)
}

/// The query of a loopback target with one parameter replaced.
pub fn with_param(target: &str, name: &str, value: &str) -> String {
    let url = url::Url::parse(&format!("http://x{target}")).unwrap();
    let pairs: Vec<(String, String)> = url
        .query_pairs()
        .map(|(k, v)| {
            if k == name {
                (k.into_owned(), value.to_string())
            } else {
                (k.into_owned(), v.into_owned())
            }
        })
        .collect();
    let mut out = url::Url::parse(&format!("http://x{}", url.path())).unwrap();
    out.query_pairs_mut().extend_pairs(pairs);
    format!("{}?{}", out.path(), out.query().unwrap_or(""))
}

pub async fn can_connect(addr: SocketAddr) -> bool {
    tokio::time::timeout(Duration::from_millis(500), TcpStream::connect(addr))
        .await
        .map(|r| r.is_ok())
        .unwrap_or(false)
}

// ---- helpers shared by the flow tests -----------------------------------------------------

use nexus_auth::{AuthError, SignedIn};

/// Unwrap an error without needing the success type to be `Debug` (token holders are not).
pub fn err<T>(result: Result<T, AuthError>) -> AuthError {
    match result {
        Ok(_) => panic!("expected an error, but it succeeded"),
        Err(e) => e,
    }
}

pub fn param(url: &str, name: &str) -> String {
    url::Url::parse(url)
        .unwrap()
        .query_pairs()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

/// The loopback page's address, read from the `redirect_uri` in a sign-in link.
pub fn callback_addr(authorization_url: &str) -> SocketAddr {
    let redirect = url::Url::parse(&param(authorization_url, "redirect_uri")).unwrap();
    format!("127.0.0.1:{}", redirect.port().unwrap())
        .parse()
        .unwrap()
}

/// A whole browser sign-in: begin, approve at the provider, hit the loopback page, wait.
pub async fn full_sign_in(fake: &Fake, client: &AuthClient, service: &Service) -> SignedIn {
    let sign_in = client.begin_sign_in(service).await.unwrap();
    let url = sign_in.authorization_url().to_string();
    let wait = tokio::spawn(sign_in.wait(Duration::from_secs(30)));
    let (addr, target) = approve(fake, &url).await;
    assert_eq!(status_of(&get(addr, &target).await), 200);
    wait.await.unwrap().unwrap()
}
