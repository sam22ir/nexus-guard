//! GitHub's device-code sign-in against a fake: polling at the server's interval, the
//! `slow_down` rule, expiry, denial, cancel and the stored record.

mod common;

use std::time::Duration;

use common::*;
use nexus_auth::{AccountTarget, AuthError, TokenSet, finish_sign_in};
use nexus_core::accounts::AccountStore;
use nexus_core::catalog::{Catalog, Service};
use nexus_core::config_dir::ConfigPaths;
use nexus_core::secrets::{MemorySecretStore, SecretStore, secret_key};
use serde_json::{Value, json};

const CLIENT_ID: &str = "Iv1.testclient";

fn github() -> Service {
    Catalog::builtin().get("github").unwrap().clone()
}

/// The gaps between polls, in milliseconds.
fn gaps(fake: &Fake) -> Vec<u128> {
    let polls = fake.state.device_polls.lock().unwrap().clone();
    polls
        .windows(2)
        .map(|w| w[1].duration_since(w[0]).as_millis())
        .collect()
}

#[tokio::test]
async fn a_device_sign_in_runs_end_to_end_and_saves_a_refreshable_account() {
    let fake = Fake::start().await;
    fake.script_device(vec![
        json!({"error": "authorization_pending"}),
        json!({"error": "authorization_pending"}),
        json!("done"),
    ]);
    let client = fake.client();
    let sign_in = client
        .begin_device_sign_in(&github(), CLIENT_ID)
        .await
        .unwrap();
    assert_eq!(sign_in.user_code(), "ABCD-1234");
    assert_eq!(
        sign_in.verification_uri(),
        format!("{}/login/device", fake.origin())
    );
    assert_eq!(sign_in.expires_in_secs(), 900);
    assert_eq!(
        url::form_urlencoded::parse(fake.hits("/device/code")[0].body.as_bytes())
            .into_owned()
            .collect::<Vec<_>>(),
        vec![("client_id".to_string(), CLIENT_ID.to_string())]
    );

    let signed_in = sign_in.wait().await.unwrap();
    let polls = fake.hits("/device/token");
    assert_eq!(polls.len(), 3);
    let poll: std::collections::HashMap<String, String> =
        url::form_urlencoded::parse(polls[0].body.as_bytes())
            .into_owned()
            .collect();
    assert_eq!(poll["client_id"], CLIENT_ID);
    assert_eq!(poll["device_code"], "dev-SECRET-1");
    assert_eq!(
        poll["grant_type"],
        "urn:ietf:params:oauth:grant-type:device_code"
    );

    // Stored like every other account, in the shared record shape.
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
        AccountTarget::New { label: "me" },
    )
    .unwrap();
    assert_eq!(account.service, "github");
    let stored = secrets
        .get(&secret_key("github", &account.id))
        .unwrap()
        .unwrap();
    let record: Value = serde_json::from_str(stored.expose()).unwrap();
    assert_eq!(
        record["token_endpoint"],
        format!("{}/device/token", fake.origin())
    );
    assert_eq!(record["client_id"], CLIENT_ID);
    assert_eq!(record["auth_method"], "none");
    assert!(
        record.get("client_secret").is_none(),
        "device flow has no client secret"
    );
    assert_eq!(
        nexus_mcp::upstream::bearer_token(&stored).unwrap(),
        record["access_token"].as_str().unwrap()
    );

    // It refreshes through the same code, and GitHub's rotation kills the old token.
    let tokens = TokenSet::from_secret(&stored).unwrap();
    let renewed = client.refresh(&github(), &tokens).await.ok().unwrap();
    let renewed: Value = serde_json::from_str(renewed.to_secret().expose()).unwrap();
    assert_ne!(renewed["access_token"], record["access_token"]);
    let again = err(client.refresh(&github(), &tokens).await);
    assert_eq!(again, AuthError::Rejected, "the used refresh token is dead");
}

/// RFC 8628: `slow_down` adds five seconds to the interval, for that poll and every later
/// one. A second `slow_down` adds five more. (A provider "second" is 10 ms in these tests.)
#[tokio::test]
async fn slow_down_adds_five_seconds_for_good() {
    let fake = Fake::start().await;
    fake.script_device(vec![
        json!({"error": "slow_down"}),
        json!({"error": "authorization_pending"}),
        json!({"error": "slow_down"}),
        json!("done"),
    ]);
    let client = fake.client();
    let sign_in = client
        .begin_device_sign_in(&github(), CLIENT_ID)
        .await
        .unwrap();
    sign_in.wait().await.unwrap();
    let gaps = gaps(&fake);
    assert_eq!(gaps.len(), 3);
    // interval 1 s -> 6 s after the first slow_down -> 11 s after the second.
    assert!(gaps[0] >= 55, "after one slow_down: {gaps:?}");
    assert!(gaps[1] >= 55, "and it stays slowed: {gaps:?}");
    assert!(gaps[2] >= 110, "after two: {gaps:?}");
}

/// GitHub's `slow_down` answer carries the new interval; a larger one than +5 s wins.
#[tokio::test]
async fn slow_down_uses_the_servers_interval_when_it_is_longer() {
    let fake = Fake::start().await;
    fake.script_device(vec![
        json!({"error": "slow_down", "interval": 20}),
        json!("done"),
    ]);
    let client = fake.client();
    let sign_in = client
        .begin_device_sign_in(&github(), CLIENT_ID)
        .await
        .unwrap();
    sign_in.wait().await.unwrap();
    assert!(gaps(&fake)[0] >= 195, "{:?}", gaps(&fake));
}

#[tokio::test]
async fn the_poll_interval_is_the_servers() {
    let fake = Fake::start().await;
    fake.configure(|c| c.device_interval = 8);
    fake.script_device(vec![
        json!({"error": "authorization_pending"}),
        json!("done"),
    ]);
    let client = fake.client();
    let started = std::time::Instant::now();
    let sign_in = client
        .begin_device_sign_in(&github(), CLIENT_ID)
        .await
        .unwrap();
    sign_in.wait().await.unwrap();
    assert!(
        started.elapsed() >= Duration::from_millis(155),
        "two waits of 80 ms"
    );
}

#[tokio::test]
async fn expired_denied_and_misconfigured_end_the_sign_in() {
    let cases = [
        (json!({"error": "expired_token"}), AuthError::Expired),
        (json!({"error": "access_denied"}), AuthError::Declined),
    ];
    for (answer, expected) in cases {
        let fake = Fake::start().await;
        fake.script_device(vec![answer]);
        let client = fake.client();
        let sign_in = client
            .begin_device_sign_in(&github(), CLIENT_ID)
            .await
            .unwrap();
        assert_eq!(err(sign_in.wait().await), expected);
        assert_eq!(fake.hits("/device/token").len(), 1, "it stops polling");
    }
    for code in ["incorrect_client_credentials", "unauthorized_client"] {
        let fake = Fake::start().await;
        fake.script_device(vec![json!({ "error": code })]);
        let client = fake.client();
        let sign_in = client
            .begin_device_sign_in(&github(), CLIENT_ID)
            .await
            .unwrap();
        assert!(
            matches!(err(sign_in.wait().await), AuthError::NotSupported(_)),
            "{code}"
        );
    }
    // An unknown error is not retried forever: three in a row end it.
    let fake = Fake::start().await;
    fake.script_device(vec![
        json!({"error": "x"}),
        json!({"error": "x"}),
        json!({"error": "x"}),
    ]);
    let client = fake.client();
    let sign_in = client
        .begin_device_sign_in(&github(), CLIENT_ID)
        .await
        .unwrap();
    assert!(matches!(err(sign_in.wait().await), AuthError::Provider(_)));
    assert_eq!(fake.hits("/device/token").len(), 3);
}

/// The code's own lifetime ends the wait even when the server keeps saying "pending".
#[tokio::test]
async fn the_codes_lifetime_ends_the_wait() {
    let fake = Fake::start().await;
    fake.configure(|c| c.device_expires_in = 3); // 30 ms
    let client = fake.client();
    let sign_in = client
        .begin_device_sign_in(&github(), CLIENT_ID)
        .await
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(3), sign_in.wait())
        .await
        .expect("it gave up");
    assert_eq!(err(result), AuthError::Expired);
}

#[tokio::test]
async fn cancel_stops_polling_at_once() {
    let fake = Fake::start().await;
    fake.configure(|c| c.device_interval = 100); // 1 s between polls
    let client = fake.client();
    let sign_in = client
        .begin_device_sign_in(&github(), CLIENT_ID)
        .await
        .unwrap();
    let cancel = sign_in.cancel_handle();
    let wait = tokio::spawn(sign_in.wait());
    tokio::time::sleep(Duration::from_millis(50)).await;
    cancel.cancel();
    let result = tokio::time::timeout(Duration::from_millis(500), wait)
        .await
        .expect("cancel ends the wait promptly")
        .unwrap();
    assert_eq!(err(result), AuthError::Cancelled);
    assert!(fake.hits("/device/token").is_empty(), "never polled");
}

/// One bad poll is not the end; three in a row are.
#[tokio::test]
async fn a_failed_poll_is_retried_but_not_forever() {
    let fake = Fake::start().await;
    fake.script_device(vec![json!("http500"), json!("done")]);
    let client = fake.client();
    let sign_in = client
        .begin_device_sign_in(&github(), CLIENT_ID)
        .await
        .unwrap();
    assert!(sign_in.wait().await.is_ok());

    let fake = Fake::start().await;
    fake.script_device(vec![
        json!("http500"),
        json!("http500"),
        json!("http500"),
        json!("done"),
    ]);
    let client = fake.client();
    let sign_in = client
        .begin_device_sign_in(&github(), CLIENT_ID)
        .await
        .unwrap();
    let error = err(sign_in.wait().await);
    assert!(
        matches!(error, AuthError::Provider(_) | AuthError::Network(_)),
        "{error}"
    );
    assert_eq!(fake.hits("/device/token").len(), 3);
}

#[tokio::test]
async fn starting_refuses_what_it_should() {
    let fake = Fake::start().await;
    let client = fake.client();

    fake.configure(|c| c.device_fail = true);
    let error = err(client.begin_device_sign_in(&github(), CLIENT_ID).await);
    assert!(error.to_string().contains("device flow"), "{error}");

    fake.configure(|c| c.device_fail = false);
    for blank in ["", "   "] {
        assert!(matches!(
            err(client.begin_device_sign_in(&github(), blank).await),
            AuthError::NotSupported(_)
        ));
    }
    // A verification page on another host than GitHub's is not shown to the user.
    fake.configure(|c| {
        c.device_verification_uri = Some(format!("{}/login/device", fake.localhost_origin()));
    });
    let error = err(client.begin_device_sign_in(&github(), CLIENT_ID).await);
    assert!(matches!(error, AuthError::Refused(_)), "{error}");
}

/// Ported from `github_auth.rs` `device_start_needs_all_three_fields`: an answer without a
/// device code, user code or verification address is not a sign-in. (A missing `expires_in`
/// or `interval` falls back to GitHub's documented defaults.)
#[tokio::test]
async fn a_start_answer_missing_a_field_is_refused() {
    for field in ["device_code", "user_code", "verification_uri"] {
        let fake = Fake::start().await;
        fake.configure(|c| c.device_drop_field = Some(field));
        let error = err(fake
            .client()
            .begin_device_sign_in(&github(), CLIENT_ID)
            .await);
        assert!(matches!(error, AuthError::Provider(_)), "{field}: {error}");
        assert!(!error.to_string().contains("SECRET"), "{field}: {error}");
    }
    for field in ["expires_in", "interval"] {
        let fake = Fake::start().await;
        fake.configure(|c| c.device_drop_field = Some(field));
        assert!(
            fake.client()
                .begin_device_sign_in(&github(), CLIENT_ID)
                .await
                .is_ok(),
            "{field} has a default"
        );
    }
}

/// Nothing in an error or its `Debug` repeats the device code or a token.
#[tokio::test]
async fn no_secret_in_any_device_error() {
    let fake = Fake::start().await;
    let mut shown = Vec::new();
    for answer in [
        json!({"error": "expired_token"}),
        json!({"error": "access_denied"}),
        json!({"error": "incorrect_client_credentials", "device_code": "dev-SECRET-1"}),
    ] {
        fake.script_device(vec![answer]);
        let client = fake.client();
        let sign_in = client
            .begin_device_sign_in(&github(), CLIENT_ID)
            .await
            .unwrap();
        let error = err(sign_in.wait().await);
        shown.push(error.to_string());
        shown.push(format!("{error:?}"));
    }
    for text in shown {
        assert!(
            !text.contains("SECRET") && !text.contains(CLIENT_ID),
            "{text}"
        );
    }
}
