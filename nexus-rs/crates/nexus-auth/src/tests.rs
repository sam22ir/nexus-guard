//! Unit tests for the pure parts: the address policy, scopes, PKCE and token parsing.
//! The flows are tested against a fake provider in `tests/`.

use std::fmt::Debug;

use nexus_core::secrets::Secret;
use serde_json::json;
use url::Url;

use crate::callback::CallbackResult;
use crate::discovery::read_scopes;
use crate::exchange::{pkce_challenge, random_token};
use crate::policy::{EndpointPolicy, extract_resource_metadata, resource_matches, resource_url};
use crate::tokens::{
    AuthMethod, TokenContext, TokenFailure, TokenSet, expiry, parse_token_response,
};
use crate::{AuthError, BrowserSignIn, DeviceSignIn, SignedIn};

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

// ---- no Debug on anything that holds a token, code or verifier --------------------------
// Ported from the plan's "remove `Debug` from token structs". `assert_not_debug::<T>()`
// compiles only when `T` does not implement `Debug` (the two blanket impls would overlap).

trait AmbiguousIfDebug<A> {
    fn check() {}
}
impl<T: ?Sized> AmbiguousIfDebug<()> for T {}
struct Marker;
impl<T: ?Sized + Debug> AmbiguousIfDebug<Marker> for T {}

macro_rules! assert_not_debug {
    ($($t:ty),+ $(,)?) => {
        $( <$t as AmbiguousIfDebug<_>>::check(); )+
    };
}

#[test]
fn types_that_hold_secrets_have_no_debug() {
    assert_not_debug!(
        TokenSet,
        TokenContext,
        SignedIn,
        BrowserSignIn,
        DeviceSignIn,
        CallbackResult
    );
}

#[test]
fn errors_are_plain_text() {
    // The error type is Debug (it is only fixed sentences); this pins that it stays small.
    let e = AuthError::Refused("The token address is not an https address.".into());
    assert!(format!("{e:?}").len() < 200);
}

// ---- the address policy --------------------------------------------------------------

#[test]
fn only_public_https_addresses_are_accepted_by_a_production_policy() {
    let policy = EndpointPolicy::strict();
    for ok in [
        "https://auth.example.com/oauth/token",
        "https://mcp.example.com",
        "https://a.b.example.co.uk/x/y?z=1",
        "https://mcp.example.com:443/mcp",
    ] {
        assert!(policy.check("endpoint", ok).is_ok(), "{ok}");
    }
    for bad in [
        "http://auth.example.com/token",
        "ftp://auth.example.com",
        "auth.example.com/token",
        "",
        "https://",
        "https://localhost/token",
        "https://127.0.0.1/token",
        "https://[::1]/token",
        "https://192.168.1.5/token",
        "https://10.0.0.1",
        "https://intranet/token",
        "https://printer.local/token",
        "https://db.internal/token",
        "https://x.lan",
        "https://x.localhost",
        "https://user:pw@auth.example.com/token",
        "https://user@auth.example.com",
        "https://auth.example.com/token#frag",
        "https://auth.example.com:8443/token",
        "http://127.0.0.1:8080/token",
    ] {
        assert!(
            matches!(policy.check("endpoint", bad), Err(AuthError::Refused(_))),
            "{bad}"
        );
    }
}

#[test]
fn plain_http_is_allowed_only_for_the_origins_a_test_names() {
    let policy = EndpointPolicy::with_loopback_origins(vec!["http://127.0.0.1:4000".into()]);
    assert!(
        policy
            .check("endpoint", "http://127.0.0.1:4000/token")
            .is_ok()
    );
    for bad in [
        "http://127.0.0.1:4001/token",
        "http://localhost:4000/token",
        "http://127.0.0.1/token",
        "http://user@127.0.0.1:4000/token",
    ] {
        assert!(policy.check("endpoint", bad).is_err(), "{bad}");
    }
    assert!(!EndpointPolicy::strict().allows_plain_http());
}

#[test]
fn endpoints_must_share_the_issuers_host() {
    let policy = EndpointPolicy::strict();
    let issuer = Url::parse("https://auth.example.com").unwrap();
    let same = Url::parse("https://auth.example.com/token").unwrap();
    let other_host = Url::parse("https://evil.example.net/token").unwrap();
    let sibling = Url::parse("https://mcp.example.com/token").unwrap();
    assert!(
        policy
            .check_same_host("token address", &same, &issuer)
            .is_ok()
    );
    for url in [&other_host, &sibling] {
        assert!(matches!(
            policy.check_same_host("token address", url, &issuer),
            Err(AuthError::Refused(_))
        ));
    }
}

#[test]
fn the_advertised_resource_must_be_this_service() {
    let service = resource_url("https://mcp.supabase.com/mcp?read_only=true").unwrap();
    assert_eq!(service.as_str(), "https://mcp.supabase.com/mcp");
    for ok in [
        "https://mcp.supabase.com/mcp",
        "https://mcp.supabase.com/mcp/",
        "https://mcp.supabase.com",
        "https://mcp.supabase.com/",
        "https://mcp.supabase.com/mcp?read_only=true",
    ] {
        assert!(resource_matches(&service, ok), "{ok}");
    }
    for bad in [
        "https://evil.example.com/mcp",
        "http://mcp.supabase.com/mcp",
        "https://mcp.supabase.com:8443/mcp",
        "https://mcp.supabase.com/other",
        "https://mcp.supabase.com/mcp2",
        "https://mcp.supabase.com/mcp/deeper",
        "https://mcp.supabase.com/mcp#frag",
        "not a url",
        "",
    ] {
        assert!(!resource_matches(&service, bad), "{bad}");
    }
}

/// Ported from `mcp_oauth.rs`: "finds_the_metadata_address_in_a_challenge".
#[test]
fn finds_the_metadata_address_in_a_challenge() {
    let www = r#"Bearer error="invalid_token", resource_metadata="https://mcp.example.com/.well-known/oauth-protected-resource/mcp""#;
    assert_eq!(
        extract_resource_metadata(www).as_deref(),
        Some("https://mcp.example.com/.well-known/oauth-protected-resource/mcp")
    );
    assert_eq!(extract_resource_metadata("Bearer realm=\"x\""), None);
    assert_eq!(
        extract_resource_metadata("Bearer resource_metadata=\"unterminated"),
        None
    );
}

// ---- scopes, PKCE ----------------------------------------------------------------------

/// Ported from `mcp_oauth.rs`: "asks_only_for_read_scopes".
#[test]
fn asks_only_for_read_scopes() {
    assert_eq!(
        read_scopes(&strings(&["read", "write", "openid"])),
        strings(&["read"])
    );
    assert_eq!(
        read_scopes(&strings(&[
            "data.records:read",
            "data.records:write",
            "schema.bases:read"
        ])),
        strings(&["data.records:read", "schema.bases:read"])
    );
    assert_eq!(
        read_scopes(&strings(&[
            "workspace:admin",
            "workspace:viewer",
            "offline_access"
        ])),
        strings(&["workspace:viewer", "offline_access"])
    );
    // Nothing read-only advertised: ask for nothing rather than guess.
    assert!(read_scopes(&strings(&["mcp_all", "global", "default"])).is_empty());
    // "read" as part of a bigger word is not a read scope.
    assert!(read_scopes(&strings(&["threads", "spread"])).is_empty());
    // A scope that also allows writing is never picked.
    assert!(read_scopes(&strings(&["read_write", "full_access:read"])).is_empty());
    // "read" first does not make a scope read-only: audit finding F58 (`issues:read_update`).
    assert!(
        read_scopes(&strings(&[
            "issues:read_update",
            "contents:read_edit",
            "files:read.create",
            "repo:read_send"
        ]))
        .is_empty()
    );
    // Real read scopes next to them still come through.
    assert_eq!(
        read_scopes(&strings(&[
            "issues:read_update",
            "issues:read",
            "projects:viewer"
        ])),
        strings(&["issues:read", "projects:viewer"])
    );
}

/// Final review, R1: the filter is a deny-list, so it grows. Scopes that name a merge,
/// an approval, money, signing or acting as someone, and wildcards, are not requested.
#[test]
fn scopes_that_name_money_approval_or_a_wildcard_are_not_requested() {
    for bad in [
        "read_merge",
        "read_approve",
        "read_transfer",
        "read_pay",
        "read:*",
        "read:merge",
        "view:approvals",
        "repo:read-merge-requests",
        "read.payments",
        "read/payment",
        "read billing",
        "billing:read",
        "read:charges",
        "read_refund",
        "viewer:sign",
        "read:impersonate",
        "read:sudo",
        "read:superuser",
        "read:elevated",
        "read:privileged",
        "read_cancel",
        "read:close",
        "read-trigger",
        "view.commit",
        "read_destroy",
        "read:drop",
        "read_purge",
        "read.wipe",
        "read/withdraw",
        "read_revoke",
        "READ_MERGE",
        "*",
        "*:read",
        "read*",
        "read:project.*",
        "read:?",
    ] {
        assert!(
            read_scopes(&strings(&[bad])).is_empty(),
            "{bad} must not be requested"
        );
    }
    // Next to them the real read scopes still come through, with `offline_access`.
    assert_eq!(
        read_scopes(&strings(&[
            "read_merge",
            "read:*",
            "project:read",
            "offline_access"
        ])),
        strings(&["project:read", "offline_access"])
    );
}

/// The shapes real providers use for read scopes keep working.
#[test]
fn real_read_scope_shapes_are_still_requested() {
    let real = [
        "read:jira-work",
        "project:read",
        "org:read",
        "read_user",
        "read_api",
        "read-mcp",
        "data:read",
        "viewer",
        "workspace:viewer",
        "data.records:read",
        "view",
        "https://example.com/auth/service.read",
    ];
    for scope in real {
        assert_eq!(
            read_scopes(&strings(&[scope])),
            strings(&[scope]),
            "{scope} must still be requested"
        );
    }
}

/// The example in RFC 7636, appendix B.
#[test]
fn pkce_challenge_matches_the_rfc_example() {
    assert_eq!(
        pkce_challenge("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk"),
        "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM"
    );
}

#[test]
fn random_tokens_are_long_url_safe_and_different() {
    let (a, b) = (random_token().unwrap(), random_token().unwrap());
    assert_ne!(a, b);
    assert_eq!(a.len(), 43);
    assert!(
        a.chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    );
}

// ---- token responses -------------------------------------------------------------------

fn ctx() -> TokenContext {
    TokenContext {
        token_endpoint: "https://auth.example.com/token".into(),
        revocation_endpoint: None,
        client_id: "cid".into(),
        client_secret: Some("client-secret-value".into()),
        auth_method: AuthMethod::Post,
        resource: Some("https://r.example.com".into()),
        scope: Some("read".into()),
        previous_refresh_token: Some("old-refresh-token".into()),
    }
}

fn parse(status: u16, body: &str) -> Result<TokenSet, TokenFailure> {
    parse_token_response(status, body.as_bytes(), 1000, &ctx())
}

fn stored(set: &TokenSet) -> serde_json::Value {
    serde_json::from_str(set.to_secret().expose()).unwrap()
}

/// Ported from `mcp_oauth.rs`: "token_answers_become_a_renewable_record".
#[test]
fn a_token_answer_becomes_a_renewable_record() {
    let t = parse(200, r#"{"access_token":"at-1234567890","expires_in":3600}"#)
        .ok()
        .unwrap();
    assert_eq!(t.expires_at(), Some(4600));
    let json = stored(&t);
    assert_eq!(
        json["refresh_token"], "old-refresh-token",
        "keeps the old one"
    );
    assert_eq!(json["token_endpoint"], "https://auth.example.com/token");
    assert_eq!(json["client_id"], "cid");
    assert_eq!(json["auth_method"], "post");
    assert_eq!(json["resource"], "https://r.example.com");
    assert_eq!(json["scope"], "read");

    let rotated = parse(
        200,
        r#"{"access_token":"at-1234567890","refresh_token":"new-refresh"}"#,
    )
    .ok()
    .unwrap();
    assert_eq!(stored(&rotated)["refresh_token"], "new-refresh");
    assert_eq!(rotated.expires_at(), None, "no lifetime given");
}

#[test]
fn only_a_bearer_access_token_is_accepted() {
    assert!(
        parse(
            200,
            r#"{"access_token":"at-1234567890","token_type":"bearer"}"#
        )
        .is_ok()
    );
    assert!(
        parse(
            200,
            r#"{"access_token":"at-1234567890","token_type":"Bearer"}"#
        )
        .is_ok()
    );
    assert!(
        parse(
            200,
            r#"{"access_token":"at-1234567890","token_type":"mac"}"#
        )
        .is_err()
    );
    for bad in [
        "{}",
        "not json",
        r#"{"access_token":""}"#,
        r#"{"access_token":5}"#,
        r#"{"access_token":"has\nnewline"}"#,
    ] {
        assert!(parse(200, bad).is_err(), "{bad}");
    }
    assert!(parse(500, r#"{"access_token":"at-1234567890"}"#).is_err());
}

/// "`expires_in` overflow handling": every shape a provider sends gives a finite expiry or
/// none, never a panic or a wrapped value.
#[test]
fn expires_in_never_overflows() {
    let ten_years = 10 * 365 * 24 * 3600;
    let at = |expires_in: &str| {
        parse(
            200,
            &format!(r#"{{"access_token":"at-1234567890","expires_in":{expires_in}}}"#),
        )
        .ok()
        .unwrap()
        .expires_at()
    };
    assert_eq!(at("3600"), Some(4600));
    assert_eq!(at("3600.9"), Some(4600));
    assert_eq!(at(r#""3600""#), Some(4600));
    assert_eq!(at("0"), Some(1000));
    assert_eq!(
        at("18446744073709551615"),
        Some(1000 + ten_years),
        "u64::MAX is clamped"
    );
    assert_eq!(at("1e300"), Some(1000 + ten_years));
    assert_eq!(at("-5"), None);
    assert_eq!(at("null"), None);
    assert_eq!(at(r#""soon""#), None);
    assert_eq!(
        expiry(u64::MAX - 1, u64::MAX),
        u64::MAX,
        "the sum saturates"
    );
}

#[test]
fn a_refused_grant_is_told_apart_from_other_failures() {
    for body in [
        r#"{"error":"invalid_grant"}"#,
        r#"{"error":"bad_refresh_token"}"#,
        r#"{"error":"invalid_client"}"#,
        r#"{"error":"incorrect_client_credentials"}"#,
    ] {
        // Providers answer 400 or 401, and GitHub answers 200.
        for status in [400, 401, 200] {
            assert!(
                matches!(parse(status, body), Err(TokenFailure::Rejected)),
                "{status} {body}"
            );
        }
    }
    for body in [
        r#"{"error":"temporarily_unavailable"}"#,
        r#"{"error":"server_error"}"#,
        "oops",
    ] {
        assert!(
            matches!(parse(503, body), Err(TokenFailure::Other(_))),
            "{body}"
        );
    }
}

/// Ported from `mcp_oauth.rs`: "stored_records_round_trip_and_other_entries_are_ignored",
/// and `github_auth.rs`: the refresh margin.
#[test]
fn stored_records_round_trip_and_refresh_shortly_before_expiry() {
    let t = parse(
        200,
        r#"{"access_token":"at-1234567890","expires_in":9000,"refresh_token":"rt-1234567890"}"#,
    )
    .ok()
    .unwrap();
    assert_eq!(t.expires_at(), Some(10_000));
    let again = TokenSet::from_secret(&t.to_secret()).unwrap();
    assert_eq!(stored(&again), stored(&t));
    assert!(!t.needs_refresh(5_000));
    assert!(t.needs_refresh(9_900));
    assert!(t.needs_refresh(20_000));
    assert!(!t.needs_refresh(0));
    let no_refresh = parse_token_response(
        200,
        br#"{"access_token":"at-1234567890","expires_in":9000}"#,
        1000,
        &TokenContext {
            previous_refresh_token: None,
            ..ctx()
        },
    )
    .ok()
    .unwrap();
    assert!(!no_refresh.can_refresh());
    assert!(
        !no_refresh.needs_refresh(u64::MAX / 2),
        "nothing to renew it with"
    );
    // A bare key, damaged data and an empty token are not records.
    for not_a_record in [
        "ghp_bareTokenValue1234",
        "garbage",
        "{}",
        r#"{"access_token":""}"#,
    ] {
        assert!(
            TokenSet::from_secret(&Secret::new(not_a_record)).is_none(),
            "{not_a_record}"
        );
    }
}

#[test]
fn a_record_that_never_expires_has_no_deadline() {
    let t = parse(200, r#"{"access_token":"at-1234567890"}"#)
        .ok()
        .unwrap();
    assert_eq!(t.expires_at(), None);
    assert!(!t.needs_refresh(u64::MAX / 2));
}

#[test]
fn the_json_has_no_secret_in_its_debug_free_accessors() {
    let t = parse(200, r#"{"access_token":"at-1234567890"}"#)
        .ok()
        .unwrap();
    // The accessors that exist return non-secret facts only.
    let shown = format!(
        "{:?} {:?} {:?}",
        t.scope(),
        t.resource(),
        t.token_endpoint()
    );
    assert!(!shown.contains("at-1234567890"));
    assert!(!shown.contains("client-secret-value"));
    let _ = json!({}); // keep serde_json::json in scope for the macro-free tests above
}
