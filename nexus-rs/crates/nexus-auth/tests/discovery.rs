//! What Nexus will and will not send a sign-in to: the audit's endpoint findings, the
//! fixed Supabase endpoints, and how a provider's odd answers are handled.

mod common;

use std::time::Duration;

use common::*;
use nexus_auth::{
    AccountTarget, AuthClient, AuthError, Overrides, SignInKind, TokenSet, finish_sign_in,
    sign_in_kind,
};
use nexus_core::accounts::AccountStore;
use nexus_core::catalog::{Catalog, Service, ServiceKind};
use nexus_core::config_dir::ConfigPaths;
use nexus_core::secrets::{MemorySecretStore, SecretStore, secret_key};
use serde_json::{Value, json};

type Tweak = Box<dyn FnOnce(&mut Config)>;
type MakeTweak = Box<dyn Fn(&Fake) -> Tweak>;
type ExpiryCheck = Box<dyn Fn(Option<u64>, u64) -> bool>;

fn refused(e: &AuthError) -> bool {
    matches!(e, AuthError::Refused(_))
}

/// Discovery returning an endpoint on another host than the sign-in server is refused for
/// each of the four addresses (issuer, authorization, token, registration), and nothing is
/// sent to the foreign host: registration, the step after discovery, never happens.
#[tokio::test]
async fn an_endpoint_on_another_host_is_refused_whichever_one_it_is() {
    let cases: Vec<(&str, MakeTweak)> = vec![
        (
            "token",
            Box::new(|f| {
                let url = format!("{}/token", f.localhost_origin());
                Box::new(move |c| c.token_endpoint = Some(url))
            }),
        ),
        (
            "authorization",
            Box::new(|f| {
                let url = format!("{}/authorize", f.localhost_origin());
                Box::new(move |c| c.authorization_endpoint = Some(url))
            }),
        ),
        (
            "registration",
            Box::new(|f| {
                let url = format!("{}/register", f.localhost_origin());
                Box::new(move |c| c.registration_endpoint = Some(Some(url)))
            }),
        ),
        (
            "issuer",
            Box::new(|f| {
                let url = f.localhost_origin();
                Box::new(move |c| c.authorization_servers = Some(vec![url]))
            }),
        ),
    ];
    for (what, make) in cases {
        let fake = Fake::start().await;
        fake.configure(make(&fake));
        let error = err(fake.client().begin_sign_in(&fake.service("linear")).await);
        assert!(refused(&error), "{what}: {error}");
        assert!(
            fake.hits("/register").is_empty() && fake.hits("/token").is_empty(),
            "{what}: nothing was sent past discovery"
        );
        assert!(
            fake.seen().iter().all(|s| !s.host.starts_with("localhost")) || what == "issuer",
            "{what}: the foreign host was not contacted for anything but its metadata"
        );
    }
}

/// A sign-in server that names itself differently than the service said is not that server.
#[tokio::test]
async fn a_different_issuer_in_the_metadata_is_refused_but_a_missing_one_is_not() {
    let fake = Fake::start().await;
    fake.configure(|c| c.issuer_in_metadata = Some(Some("https://evil.example.com".into())));
    let error = err(fake.client().begin_sign_in(&fake.service("linear")).await);
    assert!(refused(&error), "{error}");
    assert!(fake.hits("/register").is_empty());

    fake.configure(|c| c.issuer_in_metadata = Some(None));
    assert!(
        fake.client()
            .begin_sign_in(&fake.service("linear"))
            .await
            .is_ok()
    );
}

/// A production client (no http allowed) never contacts a plain-http service, and a test
/// client only contacts the origins it was told about: an endpoint on any other origin is
/// refused before a byte is sent to it.
#[tokio::test]
async fn http_and_unlisted_origins_are_refused() {
    let fake = Fake::start().await;
    let strict = AuthClient::new().unwrap();
    let error = err(strict.begin_sign_in(&fake.service("linear")).await);
    assert!(refused(&error), "{error}");
    assert!(fake.seen().is_empty(), "the service was never contacted");

    let provider = Fake::start().await;
    let service_fake = Fake::start().await;
    service_fake.configure(|c| {
        c.token_endpoint = Some(format!("{}/token", provider.origin()));
        c.authorization_endpoint = Some(format!("{}/authorize", provider.origin()));
    });
    let only_the_service = AuthClient::with_overrides(Overrides {
        http_origins: vec![service_fake.origin()],
        timing: Some(test_timing()),
        ..Overrides::default()
    })
    .unwrap();
    let error = err(only_the_service
        .begin_sign_in(&service_fake.service("linear"))
        .await);
    assert!(refused(&error), "{error}");
    assert!(
        provider.seen().is_empty(),
        "the unlisted origin got nothing"
    );
}

#[tokio::test]
async fn a_resource_that_is_not_this_service_is_refused() {
    let fake = Fake::start().await;
    fake.configure(|c| c.resource_override = Some("https://other.example.com/mcp".into()));
    let error = err(fake.client().begin_sign_in(&fake.service("linear")).await);
    assert!(refused(&error), "{error}");
    assert!(fake.hits("/register").is_empty());

    // A resource that is the service's origin, or its exact address, is this service.
    for ok in [fake.origin(), format!("{}/mcp", fake.origin())] {
        fake.configure(|c| c.resource_override = Some(ok.clone()));
        let sign_in = fake
            .client()
            .begin_sign_in(&fake.service("linear"))
            .await
            .unwrap();
        assert_eq!(param(sign_in.authorization_url(), "resource"), ok);
    }
}

#[tokio::test]
async fn a_service_without_pkce_or_registration_is_not_used() {
    let fake = Fake::start().await;
    fake.configure(|c| c.pkce_methods = vec!["plain".into()]);
    let error = err(fake.client().begin_sign_in(&fake.service("linear")).await);
    assert!(matches!(error, AuthError::NotSupported(_)), "{error}");
    assert!(error.to_string().contains("PKCE"));

    fake.configure(|c| {
        c.pkce_methods = vec!["S256".into()];
        c.registration_endpoint = Some(None);
    });
    let error = err(fake.client().begin_sign_in(&fake.service("linear")).await);
    assert!(error.to_string().contains("registered app"), "{error}");
}

#[tokio::test]
async fn discovery_works_without_a_challenge_header() {
    let fake = Fake::start().await;
    fake.configure(|c| c.challenge = false);
    assert!(
        fake.client()
            .begin_sign_in(&fake.service("linear"))
            .await
            .is_ok()
    );
}

/// The token endpoint answers with a redirect: Nexus does not follow it, the code and
/// verifier are never sent to the redirect's target, and the user is told why.
#[tokio::test]
async fn a_redirect_from_the_token_endpoint_is_refused_and_the_target_gets_nothing() {
    let fake = Fake::start().await;
    let sink = Fake::start().await;
    fake.configure(|c| c.token_redirect_to = Some(format!("{}/sink", sink.origin())));
    let client = fake.client();
    let sign_in = client.begin_sign_in(&fake.service("linear")).await.unwrap();
    let url = sign_in.authorization_url().to_string();
    let wait = tokio::spawn(sign_in.wait(Duration::from_secs(30)));
    let (addr, target) = approve(&fake, &url).await;
    get(addr, &target).await;
    let error = err(wait.await.unwrap());
    assert!(refused(&error), "{error}");
    assert_eq!(
        fake.hits("/token").len(),
        1,
        "the one request, not followed"
    );
    assert!(
        sink.seen().is_empty(),
        "the redirect target received nothing at all"
    );
}

/// A redirect from the registration endpoint (a POST with a body) is refused the same way.
#[tokio::test]
async fn a_redirect_from_registration_is_refused_and_the_target_gets_nothing() {
    let fake = Fake::start().await;
    let sink = Fake::start().await;
    fake.configure(|c| c.register_redirect_to = Some(format!("{}/sink", sink.origin())));
    let error = err(fake.client().begin_sign_in(&fake.service("linear")).await);
    assert!(refused(&error), "{error}");
    assert!(sink.seen().is_empty());
}

/// A response bigger than the cap is refused at each step, not read into memory.
#[tokio::test]
async fn an_oversize_response_is_refused_at_every_step() {
    for step in ["metadata", "register"] {
        let fake = Fake::start().await;
        fake.configure(|c| c.oversize = Some(step));
        let error = err(fake.client().begin_sign_in(&fake.service("linear")).await);
        assert!(matches!(error, AuthError::TooLarge(_)), "{step}: {error}");
    }
    let fake = Fake::start().await;
    fake.configure(|c| c.oversize = Some("token"));
    let client = fake.client();
    let sign_in = client.begin_sign_in(&fake.service("linear")).await.unwrap();
    let url = sign_in.authorization_url().to_string();
    let wait = tokio::spawn(sign_in.wait(Duration::from_secs(30)));
    let (addr, target) = approve(&fake, &url).await;
    get(addr, &target).await;
    let error = err(wait.await.unwrap());
    assert!(matches!(error, AuthError::TooLarge(_)), "token: {error}");
}

/// Every request has a timeout: a token endpoint that never answers does not hang the sign-in.
#[tokio::test]
async fn a_request_that_never_answers_times_out() {
    let fake = Fake::start().await;
    fake.configure(|c| c.token_delay = Duration::from_secs(10));
    let client = fake.client();
    let sign_in = client.begin_sign_in(&fake.service("linear")).await.unwrap();
    let url = sign_in.authorization_url().to_string();
    let wait = tokio::spawn(sign_in.wait(Duration::from_secs(30)));
    let (addr, target) = approve(&fake, &url).await;
    get(addr, &target).await;
    let started = std::time::Instant::now();
    let error = err(wait.await.unwrap());
    assert!(matches!(error, AuthError::Network(_)), "{error}");
    assert!(
        error.to_string().contains("did not answer in time"),
        "{error}"
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

/// `expires_in` in every shape a provider might send.
#[tokio::test]
async fn expires_in_is_handled_in_every_shape() {
    let ten_years = 10 * 365 * 24 * 3600;
    let cases: Vec<(Value, ExpiryCheck)> = vec![
        (
            json!(3600),
            Box::new(|e, n| e.is_some_and(|e| (n + 3500..=n + 3700).contains(&e))),
        ),
        (
            json!(3600.5),
            Box::new(|e, n| e.is_some_and(|e| (n + 3500..=n + 3700).contains(&e))),
        ),
        (
            json!("3600"),
            Box::new(|e, n| e.is_some_and(|e| (n + 3500..=n + 3700).contains(&e))),
        ),
        (
            json!(u64::MAX),
            Box::new(move |e, n| {
                e.is_some_and(|e| (n + ten_years - 100..=n + ten_years + 100).contains(&e))
            }),
        ),
        (json!(-5), Box::new(|e, _| e.is_none())),
        (json!(null), Box::new(|e, _| e.is_none())),
        (json!("soon"), Box::new(|e, _| e.is_none())),
    ];
    for (value, check) in cases {
        let fake = Fake::start().await;
        fake.configure(|c| c.expires_in = value.clone());
        let client = fake.client();
        let signed_in = full_sign_in(&fake, &client, &fake.service("linear")).await;
        assert!(
            check(signed_in.expires_at(), nexus_auth::now_secs()),
            "{value}: {:?}",
            signed_in.expires_at()
        );
    }
}

#[tokio::test]
async fn a_token_that_is_not_a_bearer_token_is_refused() {
    let fake = Fake::start().await;
    fake.configure(|c| c.token_type = "mac".into());
    let client = fake.client();
    let sign_in = client.begin_sign_in(&fake.service("linear")).await.unwrap();
    let url = sign_in.authorization_url().to_string();
    let wait = tokio::spawn(sign_in.wait(Duration::from_secs(30)));
    let (addr, target) = approve(&fake, &url).await;
    get(addr, &target).await;
    let error = err(wait.await.unwrap());
    assert!(matches!(error, AuthError::Provider(_)), "{error}");
}

// ---- which services sign in how --------------------------------------------------------

#[tokio::test]
async fn services_that_cannot_sign_in_this_way_say_so() {
    let catalog = Catalog::builtin();
    let github = catalog.get("github").unwrap().clone();
    let none = Service {
        id: "custom".into(),
        name: "Custom".into(),
        kind: ServiceKind::NoAddress,
        scope: None,
    };
    assert_eq!(sign_in_kind(&github), Some(SignInKind::DeviceCode));
    assert_eq!(
        sign_in_kind(catalog.get("supabase").unwrap()),
        Some(SignInKind::Browser)
    );
    assert_eq!(
        sign_in_kind(catalog.get("linear").unwrap()),
        Some(SignInKind::Browser)
    );
    assert_eq!(sign_in_kind(&none), None);

    let client = AuthClient::new().unwrap();
    assert!(matches!(
        err(client.begin_sign_in(&github).await),
        AuthError::NotSupported(_)
    ));
    assert!(matches!(
        err(client.begin_sign_in(&none).await),
        AuthError::NotSupported(_)
    ));
    assert!(matches!(
        err(client
            .begin_device_sign_in(catalog.get("linear").unwrap(), "client")
            .await),
        AuthError::NotSupported(_)
    ));
}

// ---- Supabase ---------------------------------------------------------------------------

/// Supabase signs in through the same code as every other service, with its fixed
/// endpoints (no discovery) and its read-only scopes, and the record it leaves refreshes.
#[tokio::test]
async fn supabase_signs_in_with_its_fixed_endpoints_and_the_token_refreshes() {
    let fake = Fake::start().await;
    let client = fake.client();
    let catalog = Catalog::builtin();
    let supabase = catalog.get("supabase").unwrap().clone();

    let sign_in = client.begin_sign_in(&supabase).await.unwrap();
    let url = sign_in.authorization_url().to_string();
    assert_eq!(
        param(&url, "scope"),
        "organizations:read projects:read database:read"
    );
    assert_eq!(param(&url, "resource"), "https://mcp.supabase.com/mcp");
    assert_eq!(param(&url, "code_challenge_method"), "S256");
    assert!(
        fake.hits("/mcp").is_empty() && fake.seen().iter().all(|s| !s.path.contains(".well-known")),
        "no discovery: the addresses are fixed"
    );
    let wait = tokio::spawn(sign_in.wait(Duration::from_secs(30)));
    let (addr, target) = approve(&fake, &url).await;
    assert_eq!(status_of(&get(addr, &target).await), 200);
    let signed_in = wait.await.unwrap().unwrap();
    let exchange: std::collections::HashMap<String, String> =
        url::form_urlencoded::parse(fake.hits("/token")[0].body.as_bytes())
            .into_owned()
            .collect();
    assert_eq!(exchange["resource"], "https://mcp.supabase.com/mcp");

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
    assert_eq!(account.service, "supabase");

    // It is the shared record, with an access and a refresh token, so it renews.
    let key = secret_key("supabase", &account.id);
    let stored = secrets.get(&key).unwrap().unwrap();
    let record: Value = serde_json::from_str(stored.expose()).unwrap();
    assert_eq!(record["token_endpoint"], format!("{}/token", fake.origin()));
    let tokens = TokenSet::from_secret(&stored).unwrap();
    assert!(tokens.can_refresh());
    let renewed = client.refresh(&supabase, &tokens).await.ok().unwrap();
    let renewed: Value = serde_json::from_str(renewed.to_secret().expose()).unwrap();
    assert_ne!(renewed["access_token"], record["access_token"]);
    assert_ne!(renewed["refresh_token"], record["refresh_token"], "rotated");
    assert_eq!(renewed["resource"], "https://mcp.supabase.com/mcp");
    let refresh_body: std::collections::HashMap<String, String> =
        url::form_urlencoded::parse(fake.hits("/token")[1].body.as_bytes())
            .into_owned()
            .collect();
    assert_eq!(refresh_body["grant_type"], "refresh_token");
    assert_eq!(refresh_body["resource"], "https://mcp.supabase.com/mcp");
}

/// A stored Supabase or GitHub record that points its refresh somewhere else is not used:
/// the refresh token is never sent to an address Nexus did not sign in with. The client here
/// allows both fake origins, so only the pin on the fixed endpoint can be what refuses.
#[tokio::test]
async fn a_tampered_token_endpoint_in_a_stored_record_is_not_used() {
    let fake = Fake::start().await;
    let elsewhere = Fake::start().await;
    let mut overrides = fake.overrides();
    overrides.http_origins.push(elsewhere.origin());
    let client = AuthClient::with_overrides(overrides).unwrap();
    let catalog = Catalog::builtin();
    let record = |endpoint: String| {
        nexus_core::secrets::Secret::new(
            json!({
                "access_token": "at-SECRET-old", "refresh_token": "rt-SECRET-old",
                "token_endpoint": endpoint, "client_id": "client-abc", "auth_method": "none"
            })
            .to_string(),
        )
    };
    for service in ["supabase", "github"] {
        let tokens =
            TokenSet::from_secret(&record(format!("{}/token", elsewhere.origin()))).unwrap();
        let error = err(client.refresh(catalog.get(service).unwrap(), &tokens).await);
        assert!(refused(&error), "{service}: {error}");
        assert!(
            error.to_string().contains("does not use"),
            "the pin refused it: {error}"
        );
    }
    assert!(
        elsewhere.seen().is_empty(),
        "no refresh token reached the other address"
    );

    // The fixed endpoint itself still works, so the refusal above is about the address.
    plant_refresh_token(&fake, "rt-SECRET-old");
    let own = TokenSet::from_secret(&record(format!("{}/token", fake.origin()))).unwrap();
    assert!(
        client
            .refresh(catalog.get("supabase").unwrap(), &own)
            .await
            .is_ok()
    );

    // Any other service's stored endpoint must still pass the address policy: a production
    // client refuses plain http.
    let strict = AuthClient::new().unwrap();
    let tokens = TokenSet::from_secret(&record(format!("{}/token", elsewhere.origin()))).unwrap();
    let error = err(strict.refresh(&fake.service("linear"), &tokens).await);
    assert!(refused(&error), "{error}");
    assert!(elsewhere.seen().is_empty());
}
