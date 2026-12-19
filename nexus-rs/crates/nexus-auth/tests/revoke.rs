//! Asking the provider to revoke a token when an account is removed: what is sent, what
//! each answer becomes, and that nothing is sent anywhere the sign-in did not go.

mod common;

use std::time::{Duration, Instant};

use common::*;
use nexus_auth::{AccountTarget, AuthClient, RevokeOutcome, TokenSet, finish_sign_in, now_secs};
use nexus_core::accounts::AccountStore;
use nexus_core::catalog::Catalog;
use nexus_core::config_dir::ConfigPaths;
use nexus_core::secrets::{MemorySecretStore, Secret, SecretStore, secret_key};
use serde_json::json;

/// A stored record for the fake provider. `revocation` is the address saved at sign-in.
fn record(fake: &Fake, refresh: Option<&str>, revocation: Option<String>) -> Secret {
    let mut value = json!({
        "access_token": "at-SECRET-old",
        "token_endpoint": format!("{}/token", fake.origin()),
        "client_id": "client-abc",
        "auth_method": "none",
        "resource": format!("{}/mcp", fake.origin()),
        "scope": "read",
    });
    if let Some(refresh) = refresh {
        value["refresh_token"] = json!(refresh);
    }
    if let Some(revocation) = revocation {
        value["revocation_endpoint"] = json!(revocation);
    }
    Secret::new(value.to_string())
}

fn tokens(secret: &Secret) -> TokenSet {
    TokenSet::from_secret(secret).unwrap()
}

fn form_of(body: &str) -> Vec<(String, String)> {
    url::form_urlencoded::parse(body.as_bytes())
        .into_owned()
        .collect()
}

fn field(body: &str, name: &str) -> Option<String> {
    form_of(body)
        .into_iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v)
}

/// A real sign-in against the fake, saved, and read back as the record the keychain holds.
async fn signed_in_record(fake: &Fake, client: &AuthClient) -> TokenSet {
    let service = fake.service("linear");
    let signed_in = full_sign_in(fake, client, &service).await;
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::new(dir.path().join("nexus-guard"));
    let secrets = MemorySecretStore::new();
    let mut store = AccountStore::open(&paths).unwrap();
    let account = finish_sign_in(
        &mut store,
        &Catalog::builtin(),
        &secrets,
        signed_in,
        AccountTarget::New { label: "work" },
    )
    .unwrap();
    let stored = secrets
        .get(&secret_key("linear", &account.id))
        .unwrap()
        .unwrap();
    TokenSet::from_secret(&stored).unwrap()
}

// ---- the request ----------------------------------------------------------------------

/// Sign-in saves the revocation address from the metadata; revoking sends the refresh
/// token with its hint and the client id, and never the access token.
#[tokio::test]
async fn sign_in_keeps_the_address_and_the_refresh_token_is_what_is_revoked() {
    let fake = Fake::start().await;
    let client = fake.client();
    let saved = signed_in_record(&fake, &client).await;
    assert_eq!(
        saved.revocation_endpoint(),
        Some(format!("{}/revoke", fake.origin()).as_str())
    );

    let outcome = client.revoke(&fake.service("linear"), &saved).await;
    assert_eq!(outcome, RevokeOutcome::Revoked);
    let hits = fake.hits("/revoke");
    assert_eq!(hits.len(), 1, "one request, no retry");
    assert_eq!(hits[0].method, "POST");
    let body = &hits[0].body;
    assert!(
        field(body, "token").unwrap().starts_with("rt-SECRET-"),
        "the refresh token is the one revoked"
    );
    assert_eq!(field(body, "token_type_hint").unwrap(), "refresh_token");
    assert_eq!(field(body, "client_id").unwrap(), "client-abc");
    assert!(!body.contains("at-SECRET"), "the access token was not sent");
    assert_eq!(hits[0].authorization, "", "a public client sends no secret");
}

/// With no refresh token the access token is what is revoked, with its own hint.
#[tokio::test]
async fn without_a_refresh_token_the_access_token_is_revoked() {
    let fake = Fake::start().await;
    let saved = tokens(&record(
        &fake,
        None,
        Some(format!("{}/revoke", fake.origin())),
    ));
    let outcome = fake.client().revoke(&fake.service("linear"), &saved).await;
    assert_eq!(outcome, RevokeOutcome::Revoked);
    let body = fake.hits("/revoke")[0].body.clone();
    assert_eq!(field(&body, "token").unwrap(), "at-SECRET-old");
    assert_eq!(field(&body, "token_type_hint").unwrap(), "access_token");
}

/// A client with a secret authenticates here the way it does at the token address:
/// HTTP Basic, or the secret in the body.
#[tokio::test]
async fn a_client_secret_is_sent_the_way_the_token_address_wants_it() {
    use base64::Engine as _;
    let fake = Fake::start().await;
    for (method, in_header) in [("basic", true), ("post", false)] {
        let secret = Secret::new(
            json!({
                "access_token": "at-SECRET-old", "refresh_token": "rt-SECRET-old",
                "token_endpoint": format!("{}/token", fake.origin()),
                "revocation_endpoint": format!("{}/revoke", fake.origin()),
                "client_id": "client-abc", "client_secret": "cs-SECRET-1",
                "auth_method": method,
            })
            .to_string(),
        );
        let before = fake.hits("/revoke").len();
        let outcome = fake
            .client()
            .revoke(&fake.service("linear"), &tokens(&secret))
            .await;
        assert_eq!(outcome, RevokeOutcome::Revoked, "{method}");
        let hit = fake.hits("/revoke")[before].clone();
        if in_header {
            let expected = format!(
                "Basic {}",
                base64::engine::general_purpose::STANDARD.encode("client-abc:cs-SECRET-1")
            );
            assert_eq!(hit.authorization, expected);
            assert!(!hit.body.contains("cs-SECRET"), "not also in the body");
        } else {
            assert_eq!(field(&hit.body, "client_secret").unwrap(), "cs-SECRET-1");
            assert_eq!(hit.authorization, "");
        }
    }
}

// ---- the answers ----------------------------------------------------------------------

#[tokio::test]
async fn a_2xx_is_revoked_a_400_or_401_is_refused_and_a_5xx_is_no_answer() {
    let cases = [
        (RevokeMode::Ok, RevokeOutcome::Revoked),
        (RevokeMode::BadRequest, RevokeOutcome::Refused),
        (RevokeMode::Unauthorized, RevokeOutcome::Refused),
        (RevokeMode::ServerError, RevokeOutcome::NoAnswer),
    ];
    for (mode, expected) in cases {
        let fake = Fake::start().await;
        fake.configure(|c| c.revoke_mode = mode);
        let saved = tokens(&record(
            &fake,
            Some("rt-SECRET-seed"),
            Some(format!("{}/revoke", fake.origin())),
        ));
        let outcome = fake.client().revoke(&fake.service("linear"), &saved).await;
        assert_eq!(outcome, expected);
        assert_eq!(fake.hits("/revoke").len(), 1, "never retried");
    }
}

/// A provider that never answers costs the short limit, not the client's long one.
#[tokio::test]
async fn a_provider_that_never_answers_is_no_answer_after_the_short_limit() {
    let fake = Fake::start().await;
    fake.configure(|c| c.revoke_delay = Duration::from_secs(30));
    let saved = tokens(&record(
        &fake,
        Some("rt-SECRET-seed"),
        Some(format!("{}/revoke", fake.origin())),
    ));
    let started = Instant::now();
    let outcome = fake.client().revoke(&fake.service("linear"), &saved).await;
    let took = started.elapsed();
    assert_eq!(outcome, RevokeOutcome::NoAnswer);
    assert!(
        took < Duration::from_millis(1200),
        "gave up at the revoke limit (400 ms here), not the 1.5 s request limit: {took:?}"
    );
}

/// A provider that is not listening at all is also "no answer", at once.
#[tokio::test]
async fn a_provider_that_is_down_is_no_answer() {
    let fake = Fake::start().await;
    let closed = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = closed.local_addr().unwrap().port();
    drop(closed);
    let saved = tokens(&Secret::new(
        json!({
            "access_token": "at-SECRET-old", "refresh_token": "rt-SECRET-seed",
            "token_endpoint": format!("http://127.0.0.1:{port}/token"),
            "revocation_endpoint": format!("http://127.0.0.1:{port}/revoke"),
            "client_id": "client-abc", "auth_method": "none",
        })
        .to_string(),
    ));
    let mut overrides = fake.overrides();
    overrides
        .http_origins
        .push(format!("http://127.0.0.1:{port}"));
    let client = AuthClient::with_overrides(overrides).unwrap();
    assert_eq!(
        client.revoke(&fake.service("linear"), &saved).await,
        RevokeOutcome::NoAnswer
    );
}

// ---- nothing is sent where the sign-in did not go -------------------------------------

/// A redirect is not followed: the target gets nothing, and the outcome says refused.
#[tokio::test]
async fn a_redirect_is_refused_and_the_target_gets_nothing() {
    let fake = Fake::start().await;
    let sink = Fake::start().await;
    fake.configure(|c| c.revoke_mode = RevokeMode::Redirect(format!("{}/sink", sink.origin())));
    let saved = tokens(&record(
        &fake,
        Some("rt-SECRET-seed"),
        Some(format!("{}/revoke", fake.origin())),
    ));
    let outcome = fake.client().revoke(&fake.service("linear"), &saved).await;
    assert_eq!(outcome, RevokeOutcome::Refused);
    assert_eq!(
        fake.hits("/revoke").len(),
        1,
        "the one request, not followed"
    );
    assert!(sink.seen().is_empty(), "the target received nothing at all");
}

/// A saved address that fails the checks is refused before anything is sent: another host,
/// userinfo, plain http for a strict client, and garbage. A hand-edited record cannot send a
/// refresh token somewhere new.
#[tokio::test]
async fn a_hostile_address_in_a_saved_record_is_refused_and_nothing_is_sent() {
    let fake = Fake::start().await;
    let elsewhere = Fake::start().await;
    let mut overrides = fake.overrides();
    overrides.http_origins.push(elsewhere.origin());
    let lenient = AuthClient::with_overrides(overrides).unwrap();
    let port = fake.addr.port();

    let hostile = [
        format!("{}/revoke", elsewhere.origin()),
        format!("{}/revoke", fake.localhost_origin()),
        format!("http://user:pw@127.0.0.1:{port}/revoke"),
        "not a url".to_string(),
        "ftp://127.0.0.1/revoke".to_string(),
        String::new(),
    ];
    for address in hostile {
        let saved = tokens(&record(
            &fake,
            Some("rt-SECRET-seed"),
            Some(address.clone()),
        ));
        let outcome = lenient.revoke(&fake.service("linear"), &saved).await;
        assert_eq!(outcome, RevokeOutcome::Refused, "{address:?}");
        assert!(!format!("{outcome:?}").contains("SECRET"));
    }

    // A production client refuses plain http outright, even at the right host.
    let strict = AuthClient::new().unwrap();
    let saved = tokens(&record(
        &fake,
        Some("rt-SECRET-seed"),
        Some(format!("{}/revoke", fake.origin())),
    ));
    assert_eq!(
        strict.revoke(&fake.service("linear"), &saved).await,
        RevokeOutcome::Refused
    );
    assert!(fake.hits("/revoke").is_empty(), "nothing reached the fake");
    assert!(elsewhere.seen().is_empty(), "nothing reached another host");
}

/// A revocation address that fails the checks at sign-in is dropped, not a sign-in failure:
/// the sign-in works and the record has none, so removing the account asks nobody.
#[tokio::test]
async fn a_hostile_address_in_the_metadata_is_dropped_at_sign_in() {
    let fake = Fake::start().await;
    let elsewhere = Fake::start().await;
    fake.configure(|c| {
        c.revocation_endpoint = Some(Some(format!("{}/revoke", fake.localhost_origin())));
    });
    let client = fake.client();
    let saved = signed_in_record(&fake, &client).await;
    assert_eq!(saved.revocation_endpoint(), None);
    assert!(saved.can_refresh(), "the sign-in itself worked");
    assert_eq!(
        client.revoke(&fake.service("linear"), &saved).await,
        RevokeOutcome::NotOffered
    );

    // Same for an address on another host entirely.
    fake.configure(|c| {
        c.revocation_endpoint = Some(Some(format!("{}/revoke", elsewhere.origin())))
    });
    let mut overrides = fake.overrides();
    overrides.http_origins.push(elsewhere.origin());
    let client = AuthClient::with_overrides(overrides).unwrap();
    let saved = signed_in_record(&fake, &client).await;
    assert_eq!(saved.revocation_endpoint(), None);
    assert!(fake.hits("/revoke").is_empty());
    assert!(elsewhere.seen().is_empty());
}

// ---- not offered ----------------------------------------------------------------------

/// A provider whose metadata has no revocation address is not asked anything.
#[tokio::test]
async fn a_provider_that_advertises_no_revocation_is_not_offered() {
    let fake = Fake::start().await;
    fake.configure(|c| c.revocation_endpoint = Some(None));
    let client = fake.client();
    let saved = signed_in_record(&fake, &client).await;
    assert_eq!(saved.revocation_endpoint(), None);
    assert_eq!(
        client.revoke(&fake.service("linear"), &saved).await,
        RevokeOutcome::NotOffered
    );
    assert!(fake.hits("/revoke").is_empty());
}

/// GitHub (needs the app's client secret) and Supabase (advertises no endpoint) are never
/// asked, even if a record names an address: both are fixed services.
#[tokio::test]
async fn github_and_supabase_are_not_offered_whatever_the_record_says() {
    let fake = Fake::start().await;
    let catalog = Catalog::builtin();
    let saved = tokens(&record(
        &fake,
        Some("rt-SECRET-seed"),
        Some(format!("{}/revoke", fake.origin())),
    ));
    for id in ["github", "supabase"] {
        let outcome = fake.client().revoke(catalog.get(id).unwrap(), &saved).await;
        assert_eq!(outcome, RevokeOutcome::NotOffered, "{id}");
    }
    assert!(fake.hits("/revoke").is_empty());
}

/// Sign-in with the fixed services leaves no revocation address in the record.
#[tokio::test]
async fn a_supabase_sign_in_saves_no_revocation_address() {
    let fake = Fake::start().await;
    let catalog = Catalog::builtin();
    let service = catalog.get("supabase").unwrap().clone();
    let client = fake.client();
    let signed_in = full_sign_in(&fake, &client, &service).await;
    let dir = tempfile::tempdir().unwrap();
    let paths = ConfigPaths::new(dir.path().join("nexus-guard"));
    let secrets = MemorySecretStore::new();
    let mut store = AccountStore::open(&paths).unwrap();
    let account = finish_sign_in(
        &mut store,
        &catalog,
        &secrets,
        signed_in,
        AccountTarget::New { label: "personal" },
    )
    .unwrap();
    let stored = secrets
        .get(&secret_key("supabase", &account.id))
        .unwrap()
        .unwrap();
    assert!(!stored.expose().contains("revocation_endpoint"));
}

// ---- the record -----------------------------------------------------------------------

/// The saved record round-trips with and without the field, and a record from before the
/// field existed still reads. A refresh keeps the address.
#[tokio::test]
async fn the_record_round_trips_with_and_without_the_address_and_refresh_keeps_it() {
    let fake = Fake::start().await;
    let without = tokens(&record(&fake, Some("rt-SECRET-seed"), None));
    assert_eq!(without.revocation_endpoint(), None);
    assert!(!without.to_secret().expose().contains("revocation_endpoint"));

    let address = format!("{}/revoke", fake.origin());
    let with = tokens(&record(
        &fake,
        Some("rt-SECRET-seed"),
        Some(address.clone()),
    ));
    assert_eq!(with.revocation_endpoint(), Some(address.as_str()));
    let again = TokenSet::from_secret(&with.to_secret()).unwrap();
    assert_eq!(again.revocation_endpoint(), Some(address.as_str()));

    plant_refresh_token(&fake, "rt-SECRET-seed");
    let renewed = fake
        .client()
        .refresh(&fake.service("linear"), &with)
        .await
        .ok()
        .unwrap();
    assert_eq!(renewed.revocation_endpoint(), Some(address.as_str()));
    assert!(renewed.expires_at().unwrap() > now_secs());
}
