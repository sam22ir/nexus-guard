//! The upstream client on its own, against the fake upstream MCP server.

mod common;

use std::collections::HashMap;
use std::sync::atomic::Ordering;

use common::*;
use nexus_core::catalog::{Catalog, Service, ServiceKind};
use nexus_core::gateway::{Provider, ProviderError};
use nexus_core::policy::{ToolInfo, ToolKind};
use nexus_core::secrets::Secret;
use nexus_mcp::upstream::{UpstreamProvider, bearer_token};
use serde_json::{Value, json};

fn linear() -> Service {
    Catalog::builtin().get("linear").unwrap().clone()
}

fn token_json(token: &str) -> Secret {
    Secret::new(json!({"access_token": token, "refresh_token": "refresh-RRRRRRRR"}).to_string())
}

fn provider(upstream: &Upstream) -> UpstreamProvider {
    let overrides = HashMap::from([("linear".to_string(), upstream.url())]);
    UpstreamProvider::with_overrides(tokio::runtime::Handle::current(), overrides).unwrap()
}

/// `Provider` is blocking (the server calls it from `spawn_blocking`), so tests do too.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
    tokio::task::spawn_blocking(f).await.unwrap()
}

async fn list(provider: UpstreamProvider, secret: Secret) -> Result<Vec<ToolInfo>, ProviderError> {
    blocking(move || provider.list_tools(&linear(), &secret)).await
}

async fn call(
    provider: UpstreamProvider,
    secret: Secret,
    tool: &'static str,
    args: Value,
) -> Result<Value, ProviderError> {
    blocking(move || provider.call_tool(&linear(), &secret, tool, &args)).await
}

/// Node: "tool kind from annotations" (remote-service) — KEEP, through the real client.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_tool_list_carries_each_tools_kind() {
    let upstream = Upstream::start().await;
    let tools = list(provider(&upstream), token_json(TOKEN_A))
        .await
        .unwrap();
    let kind = |name: &str| tools.iter().find(|t| t.name == name).unwrap().kind;
    assert_eq!(kind("list_issues"), ToolKind::Read);
    assert_eq!(kind("create_issue"), ToolKind::Write);
    assert_eq!(kind("delete_issue"), ToolKind::Destructive);
    assert_eq!(
        kind("mystery_tool"),
        ToolKind::Destructive,
        "no annotations means destructive"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn json_and_event_stream_replies_and_stateless_servers_all_work() {
    for (sse, sessions) in [(false, true), (true, true), (false, false), (true, false)] {
        let upstream = Upstream::start().await;
        upstream.state.sse.store(sse, Ordering::SeqCst);
        upstream.state.sessions.store(sessions, Ordering::SeqCst);
        let tools = list(provider(&upstream), token_json(TOKEN_A))
            .await
            .unwrap();
        assert_eq!(
            tools.len(),
            default_tools().len(),
            "sse={sse} sessions={sessions}"
        );
        let result = call(
            provider(&upstream),
            token_json(TOKEN_A),
            "list_issues",
            json!({"q": 1}),
        )
        .await
        .unwrap();
        assert_eq!(result["isError"], false, "sse={sse} sessions={sessions}");
        assert!(
            result["content"][0]["text"]
                .as_str()
                .unwrap()
                .contains("ran list_issues")
        );
    }
}

/// Each call opens its own session, so the list is read again every time.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_call_reads_the_tool_list_again() {
    let upstream = Upstream::start().await;
    let secret = token_json(TOKEN_A);
    let first = list(provider(&upstream), secret.clone()).await.unwrap();
    assert!(first.iter().any(|t| t.name == "create_issue"));
    upstream
        .state
        .tools
        .lock()
        .unwrap()
        .retain(|t| t["name"] != "create_issue");
    let second = list(provider(&upstream), secret).await.unwrap();
    assert!(
        !second.iter().any(|t| t.name == "create_issue"),
        "a tool the service stopped offering is gone"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bearer_header_carries_the_access_token_from_token_json_or_a_bare_token() {
    let upstream = Upstream::start().await;
    list(provider(&upstream), token_json(TOKEN_A))
        .await
        .unwrap();
    list(provider(&upstream), Secret::new(TOKEN_B))
        .await
        .unwrap();
    let tokens: Vec<_> = upstream
        .log()
        .into_iter()
        .filter(|l| l.method == "initialize")
        .map(|l| l.token)
        .collect();
    assert_eq!(
        tokens,
        [Some(TOKEN_A.to_string()), Some(TOKEN_B.to_string())]
    );
    // The refresh token never goes upstream.
    assert!(
        upstream
            .log()
            .iter()
            .all(|l| l.token.as_deref() != Some("refresh-RRRRRRRR"))
    );
}

#[test]
fn bearer_token_reads_the_stored_credential() {
    let ok = |s: &str| bearer_token(&Secret::new(s)).unwrap();
    assert_eq!(ok(r#"{"access_token":"abc","expires_at":1}"#), "abc");
    assert_eq!(ok("  plain-token  "), "plain-token");
    assert_eq!(ok("sbp_0123456789"), "sbp_0123456789");
    for bad in [
        r#"{"refresh_token":"only"}"#,
        r#"{"access_token":""}"#,
        r#"{"access_token":"a\nb"}"#,
        "",
        "   ",
        "two\nlines",
    ] {
        assert!(
            matches!(bearer_token(&Secret::new(bad)), Err(ProviderError::Failed(m)) if !m.contains("only")),
            "{bad:?}"
        );
    }
}

/// 401 with or without a `WWW-Authenticate` challenge means the service rejected the sign-in.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_401_is_unauthorized_with_or_without_a_challenge() {
    for challenge in [true, false] {
        let upstream = Upstream::start().await;
        upstream.accept_only(&["different"]);
        upstream.state.challenge.store(challenge, Ordering::SeqCst);
        let listed = list(provider(&upstream), token_json(TOKEN_A)).await;
        assert_eq!(
            listed.unwrap_err(),
            ProviderError::Unauthorized,
            "challenge={challenge}"
        );
        let called = call(
            provider(&upstream),
            token_json(TOKEN_A),
            "list_issues",
            json!({}),
        )
        .await;
        assert_eq!(
            called.unwrap_err(),
            ProviderError::Unauthorized,
            "challenge={challenge}"
        );
    }
}

/// Plan, audit finding on `mcp_oauth.rs`: no redirects, so the token cannot be sent on to
/// an address the catalog never named.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_redirect_is_not_followed_and_the_token_goes_nowhere_else() {
    let elsewhere = Upstream::start().await;
    let upstream = Upstream::start().await;
    *upstream.state.redirect_to.lock().unwrap() = Some(elsewhere.url());
    let error = list(provider(&upstream), token_json(TOKEN_A))
        .await
        .unwrap_err();
    assert!(matches!(error, ProviderError::Failed(_)), "{error:?}");
    assert!(
        elsewhere.log().is_empty(),
        "the redirect target was never contacted"
    );
}

/// The production provider has no overrides and speaks https only.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_production_provider_refuses_plain_http() {
    let upstream = Upstream::start().await;
    let service = Service {
        id: "plain".into(),
        name: "Plain".into(),
        kind: ServiceKind::Remote {
            mcp_url: upstream.url(),
        },
        scope: None,
    };
    let p = UpstreamProvider::new(tokio::runtime::Handle::current()).unwrap();
    let result = blocking(move || p.list_tools(&service, &token_json(TOKEN_A))).await;
    assert!(
        matches!(result, Err(ProviderError::Failed(_))),
        "{result:?}"
    );
    assert!(upstream.log().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn errors_never_contain_the_token() {
    let upstream = Upstream::start().await;
    upstream.state.server_error.store(true, Ordering::SeqCst);
    let secret = token_json(TOKEN_A);
    for error in [
        list(provider(&upstream), secret.clone()).await.unwrap_err(),
        call(
            provider(&upstream),
            secret.clone(),
            "list_issues",
            json!({}),
        )
        .await
        .unwrap_err(),
    ] {
        let ProviderError::Failed(message) = error else {
            panic!("{error:?}")
        };
        assert!(!message.contains(TOKEN_A), "{message}");
    }

    // Nothing is listening: the error says so and still says nothing secret.
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    let overrides = HashMap::from([("linear".to_string(), format!("http://{dead}/mcp"))]);
    let p = UpstreamProvider::with_overrides(tokio::runtime::Handle::current(), overrides).unwrap();
    let error = list(p, secret).await.unwrap_err();
    let ProviderError::Failed(message) = error else {
        panic!("{error:?}")
    };
    assert!(!message.contains(TOKEN_A));
}

/// A tool's own `isError: true` result is the tool's output and is passed on (with the
/// token redacted). A JSON-RPC error from the service is a protocol error: a failure with
/// fixed wording and the error's code, never the service's own message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_tool_error_result_is_passed_on_and_a_protocol_error_is_a_failure() {
    let upstream = Upstream::start().await;
    let soft = call(
        provider(&upstream),
        token_json(TOKEN_A),
        "fail_softly",
        json!({}),
    )
    .await
    .unwrap();
    assert_eq!(soft["isError"], true);
    assert_eq!(soft["content"][0]["text"], "no such issue");
    let hard = call(
        provider(&upstream),
        token_json(TOKEN_A),
        "explode",
        json!({}),
    )
    .await
    .unwrap_err();
    assert!(
        matches!(&hard, ProviderError::Failed(m)
            if m.starts_with("The service answered the request with an error (code ")
                && !m.contains("tool exploded")),
        "{hard:?}"
    );
}

/// What the agent sees on a failed call is fixed wording chosen by case. It never holds the
/// service's address (with its query), the host, the port, the client library's words or
/// the service's own error message.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failure_says_what_kind_in_fixed_words_and_never_the_address() {
    // Nothing is listening, and the address carries a query that must not reach the agent.
    let dead = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap()
    };
    let address = format!("http://{dead}/mcp?read_only=true&k=SECRETQ");
    let overrides = HashMap::from([("linear".to_string(), address)]);
    let secret = token_json(TOKEN_A);
    for error in [
        list(
            UpstreamProvider::with_overrides(tokio::runtime::Handle::current(), overrides.clone())
                .unwrap(),
            secret.clone(),
        )
        .await
        .unwrap_err(),
        call(
            UpstreamProvider::with_overrides(tokio::runtime::Handle::current(), overrides).unwrap(),
            secret.clone(),
            "list_issues",
            json!({}),
        )
        .await
        .unwrap_err(),
    ] {
        assert_eq!(
            error,
            ProviderError::Failed("Nexus could not connect to the service.".into())
        );
        let shown = format!("{error:?}");
        for forbidden in [
            "SECRETQ",
            "read_only",
            "127.0.0.1",
            &dead.port().to_string(),
            "/mcp",
            "error sending request",
            "reqwest",
        ] {
            assert!(!shown.contains(forbidden), "{forbidden}: {shown}");
        }
    }

    // The service answers with a server error: the status, nothing else.
    let upstream = Upstream::start().await;
    upstream.state.server_error.store(true, Ordering::SeqCst);
    for error in [
        list(provider(&upstream), secret.clone()).await.unwrap_err(),
        call(provider(&upstream), secret, "list_issues", json!({}))
            .await
            .unwrap_err(),
    ] {
        let ProviderError::Failed(message) = &error else {
            panic!("{error:?}")
        };
        assert!(
            message.starts_with("The service answered with HTTP status 5"),
            "{message}"
        );
        assert!(!message.contains(&upstream.url()), "{message}");
        assert!(!message.contains("127.0.0.1"), "{message}");
    }
}

/// A real service may answer `initialize` with an older protocol version than the one the
/// client offered, and does not know the newer methods. The client must settle on the older
/// one and still list and call.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_service_that_answers_with_an_older_protocol_version_still_works() {
    for version in ["2025-06-18", "2025-03-26", "2024-11-05"] {
        let upstream = Upstream::start().await;
        *upstream.state.pin_version.lock().unwrap() = Some(version.to_string());
        let tools = list(provider(&upstream), token_json(TOKEN_A))
            .await
            .unwrap();
        assert_eq!(tools.len(), default_tools().len(), "{version}");
        let result = call(
            provider(&upstream),
            token_json(TOKEN_A),
            "list_issues",
            json!({}),
        )
        .await
        .unwrap();
        assert_eq!(result["isError"], false, "{version}");
    }
}
