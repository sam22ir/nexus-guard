//! `fetch_https` refuses anything that is not https before it opens a connection.

use nexus_auth::{AuthError, fetch_https};

#[tokio::test]
async fn plain_http_and_bad_addresses_are_refused_without_a_connection() {
    // Port 1 would refuse a connection; the answer is the https rule, not a network error.
    for url in [
        "http://127.0.0.1:1/manifest.json",
        "ftp://example.com/manifest.json",
        "file:///etc/passwd",
        "not a url",
        "",
    ] {
        match fetch_https(url).await {
            Err(AuthError::Refused(_)) => {}
            other => panic!("{url:?} should be refused, got {other:?}"),
        }
    }
}
