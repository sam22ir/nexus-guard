//! The HTTP edge: Host, Origin and token checks on every route, healthz, bad bodies,
//! wrong methods and paths. The first nine tests are the nine in `mcp/local-origin.test.mjs`.

mod common;

use axum::http::{HeaderMap, HeaderValue, header};
use common::*;
use nexus_mcp::local::{HOST_REASON, ORIGIN_REASON, check_local_request};
use serde_json::json;

fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
    let mut map = HeaderMap::new();
    for (k, v) in pairs {
        map.append(
            header::HeaderName::from_bytes(k.as_bytes()).unwrap(),
            HeaderValue::from_str(v).unwrap(),
        );
    }
    map
}

const INITIALIZE: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"origin-test","version":"1"}}}"#;

/// Node: "checkLocalRequest allows loopback hosts with or without a port" — KEEP.
#[test]
fn loopback_hosts_are_allowed_with_or_without_a_port() {
    for host in [
        "127.0.0.1",
        "127.0.0.1:3939",
        "localhost:3939",
        "LOCALHOST",
        "localhost",
        "[::1]:3939",
        "[::1]",
        "::1",
    ] {
        assert_eq!(
            check_local_request(&headers(&[("host", host)])),
            Ok(()),
            "host {host}"
        );
    }
}

/// Node: "checkLocalRequest refuses foreign or lookalike hosts" — KEEP.
#[test]
fn foreign_or_lookalike_hosts_are_refused() {
    for host in [
        "evil.example",
        "evil.example:3939",
        "127.0.0.1.evil.example",
        "127.0.0.1.evil.example:3939",
        "localhost.evil.example",
        "[::2]:3939",
        "[::1",
        "127.0.0.1:99999",
        "127.0.0.1:",
        ":3939",
    ] {
        let verdict = check_local_request(&headers(&[("host", host)]));
        assert_eq!(verdict, Err(HOST_REASON), "host {host}");
    }
    assert!(HOST_REASON.contains("this computer (127.0.0.1)"));
}

/// Node: "checkLocalRequest refuses a missing or empty Host" — KEEP, plus two Host headers.
#[test]
fn a_missing_empty_or_repeated_host_is_refused() {
    assert_eq!(check_local_request(&HeaderMap::new()), Err(HOST_REASON));
    for host in ["", "   "] {
        assert_eq!(
            check_local_request(&headers(&[("host", host)])),
            Err(HOST_REASON)
        );
    }
    let two = headers(&[("host", "127.0.0.1"), ("host", "localhost")]);
    assert_eq!(check_local_request(&two), Err(HOST_REASON));
}

/// Node: "checkLocalRequest refuses any Origin header, including null and loopback values" — KEEP.
#[test]
fn any_origin_header_is_refused_including_null_and_loopback() {
    for origin in [
        "null",
        "http://127.0.0.1:3939",
        "http://localhost:3939",
        "https://evil.example",
        "",
    ] {
        let verdict =
            check_local_request(&headers(&[("host", "127.0.0.1:3939"), ("origin", origin)]));
        assert_eq!(verdict, Err(ORIGIN_REASON), "origin {origin:?}");
    }
    assert!(ORIGIN_REASON.contains("web pages"));
}

/// Node: "checkLocalRequest allows a request with no Origin" — KEEP.
#[test]
fn a_request_with_no_origin_is_allowed() {
    assert_eq!(
        check_local_request(&headers(&[("host", "127.0.0.1:3939")])),
        Ok(())
    );
}

/// Node: "HTTP: a foreign Host is refused with 403 on every route" — ADAPT: the routes are
/// now /healthz, /mcp and the paths the old server had, and the check also runs before the
/// token check.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_foreign_host_is_refused_with_403_on_every_route() {
    let nexus = TestNexus::start().await;
    let raw = nexus.raw();
    let bearer = format!("Bearer {}", nexus.token);
    let cases: [(&str, &str, Option<&[u8]>); 5] = [
        ("GET", "/healthz", None),
        ("GET", "/context", None),
        ("GET", "/nexus_context", None),
        ("POST", "/session", Some(b"{}")),
        ("POST", "/mcp", Some(INITIALIZE.as_bytes())),
    ];
    for (method, path, body) in cases {
        // With a good token, and with none: the Host check comes first either way.
        for auth in [Some(bearer.as_str()), None] {
            let mut h = vec![
                ("host", "evil.example"),
                ("content-type", "application/json"),
            ];
            if let Some(auth) = auth {
                h.push(("authorization", auth));
            }
            let res = raw.request(method, path, &h, body).await;
            assert_eq!(res.status, 403, "{method} {path}");
            let body = res.json();
            assert_eq!(body["ok"], false);
            assert!(body["error"].as_str().unwrap().contains("this computer"));
        }
    }
}

/// Node: "HTTP: a foreign Host with a port is refused too" — KEEP.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_foreign_host_with_a_port_is_refused_too() {
    let nexus = TestNexus::start().await;
    let res = nexus
        .raw()
        .request("GET", "/healthz", &[("host", "evil.example:3939")], None)
        .await;
    assert_eq!(res.status, 403);
}

/// Node: "HTTP: any Origin header is refused on /mcp" — KEEP, with a valid token so the
/// Origin check is what stops it, and an empty Origin.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn any_origin_header_is_refused_on_mcp_even_with_the_token() {
    let nexus = TestNexus::start().await;
    let raw = nexus.raw();
    let host = raw.host();
    let bearer = format!("Bearer {}", nexus.token);
    for origin in ["null", "http://127.0.0.1:3939", ""] {
        let res = raw
            .request(
                "POST",
                "/mcp",
                &[
                    ("host", &host),
                    ("origin", origin),
                    ("authorization", &bearer),
                    ("content-type", "application/json"),
                ],
                Some(INITIALIZE.as_bytes()),
            )
            .await;
        assert_eq!(res.status, 403, "origin {origin:?}");
        assert!(res.json()["error"].as_str().unwrap().contains("web pages"));
    }
    // The same on /healthz.
    let res = raw
        .request(
            "GET",
            "/healthz",
            &[("host", &host), ("origin", "null")],
            None,
        )
        .await;
    assert_eq!(res.status, 403);
}

/// Node: "HTTP: the default Host from fetch still reaches /healthz" and "GET /healthz
/// reports ok" — KEEP. It needs no token.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn healthz_answers_without_a_token() {
    let nexus = TestNexus::start().await;
    let res = nexus.raw().get("/healthz").await;
    assert_eq!(res.status, 200);
    assert_eq!(
        res.json(),
        json!({"ok": true, "service": "nexus-http", "transport": "streamable-http"})
    );
    // A real HTTP client (which sets its own Host) gets the same.
    let body: serde_json::Value = reqwest::get(format!("http://127.0.0.1:{}/healthz", nexus.port))
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(body["ok"], true);
}

/// Plan: "requires a random bearer token". Everything but /healthz needs it; a 401 carries
/// no OAuth metadata, so an agent does not go looking for a sign-in server.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_route_but_healthz_needs_the_bearer_token() {
    let nexus = TestNexus::start().await;
    let raw = nexus.raw();
    let host = raw.host();
    let wrong = "Bearer 0000000000000000000000000000000000000000000000000000000000000000";
    let same_length_prefix = format!("Bearer {}", &nexus.token[..nexus.token.len() - 1]);
    for (method, path) in [
        ("POST", "/mcp"),
        ("GET", "/mcp"),
        ("DELETE", "/mcp"),
        ("GET", "/anything"),
        ("POST", "/session"),
    ] {
        for auth in [
            None,
            Some(wrong),
            Some(same_length_prefix.as_str()),
            Some("Basic abc"),
            Some("Bearer"),
            Some("bearer "),
        ] {
            let mut h = vec![("host", host.as_str())];
            if let Some(auth) = auth {
                h.push(("authorization", auth));
            }
            let res = raw.request(method, path, &h, None).await;
            assert_eq!(res.status, 401, "{method} {path} {auth:?}");
            let www = res.header("www-authenticate").unwrap();
            assert!(
                www.starts_with("Bearer") && !www.contains("resource_metadata"),
                "{www}"
            );
            assert_eq!(res.json()["ok"], false);
        }
    }
    // The token in the URL is not accepted.
    let res = raw
        .request(
            "POST",
            &format!("/mcp?token={}", nexus.token),
            &[("host", &host)],
            Some(b"{}"),
        )
        .await;
    assert_eq!(res.status, 401);
    // The right token reaches the route: an unknown path is then a plain 404.
    let bearer = format!("Bearer {}", nexus.token);
    let res = raw
        .request(
            "GET",
            "/does-not-exist",
            &[("host", &host), ("authorization", &bearer)],
            None,
        )
        .await;
    assert_eq!(res.status, 404);
    assert_eq!(res.json()["ok"], false);
}

/// Node: "POST /mcp rejects bad bodies; wrong methods and paths get 405/404" — ADAPT. Where
/// the MCP library owns the answer, the test asks for "a client error and the server still
/// alive" rather than one exact status.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_bodies_and_wrong_methods_are_refused_and_the_server_stays_up() {
    let nexus = TestNexus::start().await;
    let raw = nexus.raw();
    let host = raw.host();
    let bearer = format!("Bearer {}", nexus.token);
    let json_headers = |extra: &'static [(&'static str, &'static str)]| {
        let mut h = vec![
            ("host", host.clone()),
            ("authorization", bearer.clone()),
            ("content-type", "application/json".to_string()),
            ("accept", "application/json, text/event-stream".to_string()),
        ];
        h.extend(extra.iter().map(|(k, v)| (*k, v.to_string())));
        h
    };
    let send = |method: &'static str,
                path: &'static str,
                extra: &'static [(&'static str, &'static str)],
                body: Option<Vec<u8>>| {
        let h = json_headers(extra);
        async move {
            let refs: Vec<(&str, &str)> = h.iter().map(|(k, v)| (*k, v.as_str())).collect();
            raw.request(method, path, &refs, body.as_deref()).await
        }
    };

    let res = send("POST", "/mcp", &[], Some(b"{not valid json".to_vec())).await;
    assert!(
        (400..500).contains(&res.status),
        "invalid JSON -> {}",
        res.status
    );
    let res = send("POST", "/mcp", &[], Some(b"[]".to_vec())).await;
    assert!(
        (400..500).contains(&res.status),
        "empty batch -> {}",
        res.status
    );

    // Over the 1 MiB cap, with a Content-Length and as a chunked body: both are 413. Status 0
    // (a reset that threw the reply away) is accepted only on Windows, where a server that
    // closes on a body it has not read can look like that.
    let big = format!(r#"{{"data":"{}"}}"#, "x".repeat(2 * 1024 * 1024));
    let res = send("POST", "/mcp", &[], Some(big.clone().into_bytes())).await;
    assert!(
        res.status == 413 || (cfg!(windows) && res.status == 0),
        "oversized with Content-Length -> {}",
        res.status
    );
    let chunked_headers = json_headers(&[]);
    let refs: Vec<(&str, &str)> = chunked_headers
        .iter()
        .map(|(k, v)| (*k, v.as_str()))
        .collect();
    let res = raw
        .request_chunked("POST", "/mcp", &refs, big.as_bytes(), 64 * 1024)
        .await;
    assert!(
        res.status == 413 || (cfg!(windows) && res.status == 0),
        "oversized chunked -> {}",
        res.status
    );
    // A chunked body under the cap still works as a normal request.
    let small = br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;
    let res = raw.request_chunked("POST", "/mcp", &refs, small, 16).await;
    assert!(
        !matches!(res.status, 0 | 413 | 500),
        "small chunked body -> {}",
        res.status
    );

    // GET and DELETE without a session, a made-up session, and other methods.
    for (method, extra) in [
        ("GET", &[][..]),
        ("DELETE", &[][..]),
        ("DELETE", &[("mcp-session-id", "no-such-session")][..]),
        ("PUT", &[][..]),
        ("PATCH", &[][..]),
    ] {
        let res = send(method, "/mcp", extra, None).await;
        assert!(
            (400..500).contains(&res.status),
            "{method} {extra:?} -> {}",
            res.status
        );
    }

    // A call with an unknown session id is refused, not run.
    let res = send(
        "POST",
        "/mcp",
        &[("mcp-session-id", "no-such-session")],
        Some(br#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#.to_vec()),
    )
    .await;
    assert!(
        (400..500).contains(&res.status),
        "unknown session -> {}",
        res.status
    );

    // Still alive and still serving.
    assert_eq!(nexus.raw().get("/healthz").await.status, 200);
    let mut agent = nexus.agent("after-abuse").await;
    let list = agent.call("tools/list", json!({})).await;
    assert_eq!(list["result"]["tools"].as_array().unwrap().len(), 3);
}

/// Windows and macOS clients may send `Authorization: bearer` in any case.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_bearer_scheme_is_case_insensitive() {
    let nexus = TestNexus::start().await;
    let raw = nexus.raw();
    let host = raw.host();
    let auth = format!("BEARER {}", nexus.token);
    let res = raw
        .request(
            "GET",
            "/nothing-here",
            &[("host", &host), ("authorization", &auth)],
            None,
        )
        .await;
    assert_eq!(res.status, 404);
}
