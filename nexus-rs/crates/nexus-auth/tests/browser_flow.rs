//! The browser sign-in against a fake provider: the whole flow, and the loopback page's
//! behaviour with stray, wrong and repeated requests, cancel and a deadline.

mod common;

use std::time::Duration;

use common::*;
use nexus_auth::{AccountTarget, AuthError, finish_sign_in};
use nexus_core::accounts::AccountStore;
use nexus_core::catalog::Catalog;
use nexus_core::config_dir::ConfigPaths;
use nexus_core::secrets::{MemorySecretStore, SecretStore, secret_key};
use serde_json::Value;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;

fn form_of(body: &str) -> std::collections::HashMap<String, String> {
    url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect()
}

/// The whole flow: discovery, registration, the link, the callback, the exchange (with
/// PKCE checked by the provider), and the account saved with a record `nexus-mcp` can use.
#[tokio::test]
async fn a_sign_in_runs_end_to_end_and_saves_a_usable_account() {
    let fake = Fake::start().await;
    let client = fake.client();
    let service = fake.service("linear");

    let sign_in = client.begin_sign_in(&service).await.unwrap();
    let url = sign_in.authorization_url().to_string();
    assert!(
        url.starts_with(&format!("{}/authorize?", fake.origin())),
        "{url}"
    );
    assert_eq!(param(&url, "response_type"), "code");
    assert_eq!(param(&url, "client_id"), "client-abc");
    assert_eq!(param(&url, "code_challenge_method"), "S256");
    assert_eq!(param(&url, "resource"), format!("{}/mcp", fake.origin()));
    assert_eq!(
        param(&url, "scope"),
        "read offline_access",
        "read scopes only"
    );
    assert!(param(&url, "state").len() >= 40);
    assert!(param(&url, "redirect_uri").starts_with("http://127.0.0.1:"));
    assert!(param(&url, "redirect_uri").ends_with("/oauth/callback"));

    // Registration named the loopback page and no client secret.
    let registration: Value = serde_json::from_str(&fake.hits("/register")[0].body).unwrap();
    assert_eq!(
        registration["redirect_uris"][0],
        param(&url, "redirect_uri")
    );
    assert_eq!(registration["token_endpoint_auth_method"], "none");

    let state = param(&url, "state");
    let wait = tokio::spawn(sign_in.wait(Duration::from_secs(30)));
    let (addr, target) = approve(&fake, &url).await;
    let page = get(addr, &target).await;
    assert_eq!(status_of(&page), 200);
    let code = param(&format!("http://x{target}"), "code");
    assert!(code.contains("SECRET"));
    assert!(!page.contains(&code), "the page never echoes the code");
    assert!(!page.contains(&state), "or the state");
    assert_eq!(
        header_of(&page, "referrer-policy").as_deref(),
        Some("no-referrer")
    );
    assert_eq!(
        header_of(&page, "cache-control").as_deref(),
        Some("no-store")
    );
    assert!(header_of(&page, "content-security-policy").is_some());
    let signed_in = wait.await.unwrap().unwrap();

    // The provider checked PKCE (the verifier hashes to the challenge), the single-use code,
    // the redirect and the resource, or it would have refused the exchange.
    let exchange = form_of(&fake.hits("/token")[0].body);
    assert_eq!(exchange["grant_type"], "authorization_code");
    assert_eq!(exchange["code_verifier"].len(), 43);
    assert_eq!(exchange["resource"], format!("{}/mcp", fake.origin()));
    assert_eq!(exchange["redirect_uri"], param(&url, "redirect_uri"));

    // Saved like any other account.
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::new(dir.path().join("nexus-guard"));
    let catalog = Catalog::builtin();
    let secrets = MemorySecretStore::new();
    let mut store = AccountStore::open(&paths).unwrap();
    let account = finish_sign_in(
        &mut store,
        &catalog,
        &secrets,
        signed_in,
        AccountTarget::New { label: "work" },
    )
    .unwrap();
    assert_eq!(
        (account.service.as_str(), account.label.as_str()),
        ("linear", "work")
    );
    let secret = secrets
        .get(&secret_key("linear", &account.id))
        .unwrap()
        .expect("the record is in the secret store");
    let record: Value = serde_json::from_str(secret.expose()).unwrap();
    assert!(
        record["access_token"]
            .as_str()
            .unwrap()
            .starts_with("at-SECRET-")
    );
    assert!(
        record["refresh_token"]
            .as_str()
            .unwrap()
            .starts_with("rt-SECRET-")
    );
    assert_eq!(record["token_endpoint"], format!("{}/token", fake.origin()));
    assert_eq!(record["client_id"], "client-abc");
    assert_eq!(record["auth_method"], "none");
    assert_eq!(record["resource"], format!("{}/mcp", fake.origin()));
    let expires_at = record["expires_at"].as_u64().unwrap();
    let now = nexus_auth::now_secs();
    assert!(
        (now + 3500..=now + 3700).contains(&expires_at),
        "{expires_at} vs {now}"
    );

    // `nexus-mcp` reads exactly this record: its bearer token is the access token.
    assert_eq!(
        nexus_mcp::upstream::bearer_token(&secret).unwrap(),
        record["access_token"].as_str().unwrap()
    );
    // And a service echoing the record back shows `[redacted]` for the secrets only.
    let echoed = format!(
        "{} {} scope={} client={}",
        record["access_token"].as_str().unwrap(),
        record["refresh_token"].as_str().unwrap(),
        record["scope"].as_str().unwrap(),
        record["client_id"].as_str().unwrap()
    );
    assert_eq!(
        secret.redact(&echoed),
        "[redacted] [redacted] scope=read client=client-abc"
    );
}

/// A callback whose state is wrong is refused and the wait goes on, so a stray page or a
/// local process cannot end the user's sign-in (the old code gave up on the first request).
#[tokio::test]
async fn a_wrong_state_is_refused_and_the_wait_continues() {
    let fake = Fake::start().await;
    let client = fake.client();
    let sign_in = client.begin_sign_in(&fake.service("linear")).await.unwrap();
    let url = sign_in.authorization_url().to_string();
    let wait = tokio::spawn(sign_in.wait(Duration::from_secs(30)));
    let (addr, target) = approve(&fake, &url).await;

    let forged = with_param(&target, "state", "attacker-chosen-state");
    let page = get(addr, &forged).await;
    assert_eq!(status_of(&page), 400);
    assert!(
        !page.contains("attacker-chosen-state"),
        "never echoes what it was sent"
    );
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!wait.is_finished(), "a wrong state does not end the wait");
    assert!(fake.hits("/token").is_empty(), "and nothing was exchanged");

    assert_eq!(status_of(&get(addr, &target).await), 200);
    assert!(wait.await.unwrap().is_ok(), "the real callback still works");
}

/// Strays do not end the wait or reach the token endpoint: a silent connection, junk, the
/// browser's favicon request, a POST, a missing or repeated state, and a foreign `Host`.
#[tokio::test]
async fn stray_connections_and_wrong_requests_do_not_end_the_wait() {
    let fake = Fake::start().await;
    let client = fake.client();
    let sign_in = client.begin_sign_in(&fake.service("linear")).await.unwrap();
    let url = sign_in.authorization_url().to_string();
    let wait = tokio::spawn(sign_in.wait(Duration::from_secs(30)));
    let (addr, target) = approve(&fake, &url).await;

    // A client that connects first and says nothing, and one that stops mid-request.
    let _silent = TcpStream::connect(addr).await.unwrap();
    let mut half = TcpStream::connect(addr).await.unwrap();
    half.write_all(b"GET /oauth/callb").await.unwrap();

    assert_eq!(
        status_of(&raw(addr, "\u{0}\u{1}garbage\r\n\r\n").await),
        400
    );
    assert_eq!(status_of(&get(addr, "/favicon.ico").await), 404);
    assert_eq!(status_of(&get(addr, "/").await), 404);
    let post = format!(
        "POST /oauth/callback HTTP/1.1\r\nHost: {addr}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
    );
    assert_eq!(status_of(&raw(addr, &post).await), 405);
    assert_eq!(
        status_of(&get(addr, "/oauth/callback?code=abc").await),
        400,
        "no state"
    );
    let repeated = format!("{target}&state=second");
    assert_eq!(
        status_of(&get(addr, &repeated).await),
        400,
        "two states are ambiguous"
    );
    // The right path, code and state but a Host that is not the loopback address.
    let foreign_host =
        format!("GET {target} HTTP/1.1\r\nHost: evil.example.com\r\nConnection: close\r\n\r\n");
    assert_eq!(status_of(&raw(addr, &foreign_host).await), 400);
    let no_host = format!("GET {target} HTTP/1.1\r\nConnection: close\r\n\r\n");
    assert_eq!(status_of(&raw(addr, &no_host).await), 400);

    assert!(!wait.is_finished(), "none of that ended the wait");
    assert!(fake.hits("/token").is_empty());

    assert_eq!(status_of(&get(addr, &target).await), 200);
    assert!(wait.await.unwrap().is_ok());
}

/// One use: after the first valid callback the port is closed, so a replay cannot be heard.
#[tokio::test]
async fn the_loopback_page_closes_after_the_first_valid_callback() {
    let fake = Fake::start().await;
    let client = fake.client();
    let sign_in = client.begin_sign_in(&fake.service("linear")).await.unwrap();
    let url = sign_in.authorization_url().to_string();
    let wait = tokio::spawn(sign_in.wait(Duration::from_secs(30)));
    let (addr, target) = approve(&fake, &url).await;
    assert!(can_connect(addr).await, "open while waiting");
    assert_eq!(status_of(&get(addr, &target).await), 200);
    assert!(wait.await.unwrap().is_ok());
    assert!(
        !can_connect(addr).await,
        "closed: a replayed callback finds nothing"
    );
    assert_eq!(
        fake.hits("/token").len(),
        1,
        "and the code was exchanged once"
    );
}

/// Cancel ends the wait at once, closes the page and exchanges nothing.
#[tokio::test]
async fn cancel_stops_the_wait_closes_the_page_and_sends_nothing() {
    let fake = Fake::start().await;
    let client = fake.client();
    let sign_in = client.begin_sign_in(&fake.service("linear")).await.unwrap();
    let addr = callback_addr(sign_in.authorization_url());
    let cancel = sign_in.cancel_handle();
    let wait = tokio::spawn(sign_in.wait(Duration::from_secs(30)));
    tokio::time::sleep(Duration::from_millis(50)).await;
    cancel.cancel();
    let result = tokio::time::timeout(Duration::from_secs(20), wait)
        .await
        .expect("cancel ends the wait promptly")
        .unwrap();
    assert_eq!(err(result), AuthError::Cancelled);
    assert!(!can_connect(addr).await);
    assert!(fake.hits("/token").is_empty());
    cancel.cancel(); // a second cancel is harmless
}

/// Cancelling while the code is being exchanged also saves nothing.
#[tokio::test]
async fn cancel_during_the_exchange_returns_cancelled() {
    let fake = Fake::start().await;
    fake.configure(|c| c.token_delay = Duration::from_millis(1000));
    let client = fake.client();
    let sign_in = client.begin_sign_in(&fake.service("linear")).await.unwrap();
    let url = sign_in.authorization_url().to_string();
    let cancel = sign_in.cancel_handle();
    let wait = tokio::spawn(sign_in.wait(Duration::from_secs(30)));
    let (addr, target) = approve(&fake, &url).await;
    assert_eq!(status_of(&get(addr, &target).await), 200);
    tokio::time::sleep(Duration::from_millis(150)).await;
    cancel.cancel();
    assert_eq!(err(wait.await.unwrap()), AuthError::Cancelled);
}

#[tokio::test]
async fn the_deadline_ends_the_wait_and_closes_the_page() {
    let fake = Fake::start().await;
    let client = fake.client();
    let sign_in = client.begin_sign_in(&fake.service("linear")).await.unwrap();
    let addr = callback_addr(sign_in.authorization_url());
    let result = sign_in.wait(Duration::from_millis(200)).await;
    assert_eq!(err(result), AuthError::TimedOut);
    assert!(!can_connect(addr).await);
    assert!(fake.hits("/token").is_empty());
}

/// The provider sends the user back with `error=…` (they pressed Deny): the sign-in is
/// declined, the page says so in fixed words, and nothing is exchanged.
#[tokio::test]
async fn a_denied_sign_in_is_declined_without_echoing_the_providers_words() {
    let fake = Fake::start().await;
    let client = fake.client();
    let sign_in = client.begin_sign_in(&fake.service("linear")).await.unwrap();
    let url = sign_in.authorization_url().to_string();
    let state = param(&url, "state");
    let addr = callback_addr(&url);
    let wait = tokio::spawn(sign_in.wait(Duration::from_secs(30)));
    let target = format!(
        "/oauth/callback?error=access_denied&error_description=%3Cscript%3Eevil%3C%2Fscript%3E&state={state}"
    );
    let page = get(addr, &target).await;
    assert_eq!(status_of(&page), 200);
    assert!(!page.contains("evil") && !page.contains("access_denied") && !page.contains(&state));
    assert_eq!(err(wait.await.unwrap()), AuthError::Declined);
    assert!(fake.hits("/token").is_empty());
}

/// A denial that does not carry the right state is just another stray request.
#[tokio::test]
async fn an_error_with_the_wrong_state_does_not_end_the_wait() {
    let fake = Fake::start().await;
    let client = fake.client();
    let sign_in = client.begin_sign_in(&fake.service("linear")).await.unwrap();
    let url = sign_in.authorization_url().to_string();
    let addr = callback_addr(&url);
    let wait = tokio::spawn(sign_in.wait(Duration::from_secs(30)));
    let page = get(addr, "/oauth/callback?error=access_denied&state=nope").await;
    assert_eq!(status_of(&page), 400);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!wait.is_finished());
    wait.abort();
}

/// No token, code, state or verifier in any error text or its `Debug`, even when the
/// provider's own error answer repeats what Nexus sent.
#[tokio::test]
async fn failures_never_carry_a_code_state_verifier_or_token() {
    let fake = Fake::start().await;
    fake.configure(|c| {
        c.fail_exchange = true;
        c.echo_in_errors = true;
    });
    let client = fake.client();
    let sign_in = client.begin_sign_in(&fake.service("linear")).await.unwrap();
    let url = sign_in.authorization_url().to_string();
    let state = param(&url, "state");
    let wait = tokio::spawn(sign_in.wait(Duration::from_secs(30)));
    let (addr, target) = approve(&fake, &url).await;
    let code = param(&format!("http://x{target}"), "code");
    get(addr, &target).await;
    let error = err(wait.await.unwrap());
    let verifier = form_of(&fake.hits("/token")[0].body)["code_verifier"].clone();
    assert!(
        fake.hits("/token")[0].body.contains(&code),
        "the fake really did receive (and echo) the code"
    );
    for shown in [error.to_string(), format!("{error:?}")] {
        for secret in [&code, &state, &verifier, "SECRET"] {
            assert!(!shown.contains(secret), "{secret} in {shown}");
        }
    }
    assert!(matches!(error, AuthError::Provider(_)));
}
