//! Update checking, against fixture manifests signed with keys made for each test. Nothing
//! here touches the network, and no real key exists anywhere.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};

use crate::fake::FakeFetcher;
use crate::update::{
    CURRENT_VERSION, UPDATE_MANIFEST_URL, UPDATE_PUBLIC_KEY_B64, UpdateCheck, UpdateConfig,
    UpdateError, check, parse_version,
};

const URL: &str = "https://updates.example.test/nexus/manifest.json";

struct Signer(Ed25519KeyPair);

impl Signer {
    fn new() -> Signer {
        let pkcs8 = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        Signer(Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap())
    }

    fn public_b64(&self) -> String {
        STANDARD.encode(self.0.public_key().as_ref())
    }

    fn sign_b64(&self, bytes: &[u8]) -> String {
        STANDARD.encode(self.0.sign(bytes).as_ref())
    }

    fn config(&self) -> UpdateConfig {
        UpdateConfig {
            public_key_b64: self.public_b64(),
            manifest_url: URL.to_string(),
        }
    }

    /// Serve `manifest` and its signature the way the release channel would.
    fn publish(&self, fetcher: &FakeFetcher, manifest: &str) {
        fetcher.serve(URL, manifest.as_bytes());
        fetcher.serve(
            &format!("{URL}.sig"),
            self.sign_b64(manifest.as_bytes()).as_bytes(),
        );
    }
}

fn manifest(version: &str) -> String {
    format!(
        r#"{{"version":"{version}","notes":"Fixes.\nMore fixes.","page":"https://example.test/nexus/releases/{version}"}}"#
    )
}

#[tokio::test]
async fn a_newer_signed_manifest_is_offered() {
    let signer = Signer::new();
    let fetcher = FakeFetcher::new();
    signer.publish(&fetcher, &manifest("1.2.3"));
    let found = check(&signer.config(), "1.2.2", &fetcher).await.unwrap();
    match found {
        UpdateCheck::Available(release) => {
            assert_eq!(release.version, "1.2.3");
            assert_eq!(release.page, "https://example.test/nexus/releases/1.2.3");
            assert_eq!(release.notes, "Fixes.\nMore fixes.");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        fetcher.asked(),
        vec![URL.to_string(), format!("{URL}.sig")],
        "two plain requests and nothing else"
    );
}

#[tokio::test]
async fn an_equal_or_older_signed_manifest_is_not_an_update() {
    let signer = Signer::new();
    for served in ["1.2.2", "1.2.1", "1.0.9", "0.9.9"] {
        let fetcher = FakeFetcher::new();
        signer.publish(&fetcher, &manifest(served));
        assert_eq!(
            check(&signer.config(), "1.2.2", &fetcher).await.unwrap(),
            UpdateCheck::UpToDate,
            "{served} against 1.2.2"
        );
    }
    // Numbers, not text: 1.10.0 is newer than 1.9.0.
    let fetcher = FakeFetcher::new();
    signer.publish(&fetcher, &manifest("1.10.0"));
    assert!(matches!(
        check(&signer.config(), "1.9.0", &fetcher).await.unwrap(),
        UpdateCheck::Available(_)
    ));
}

#[tokio::test]
async fn a_tampered_manifest_is_refused_even_though_its_signature_is_well_formed() {
    let signer = Signer::new();
    let fetcher = FakeFetcher::new();
    signer.publish(&fetcher, &manifest("1.2.3"));
    // The page link is swapped after signing.
    let evil = manifest("1.2.3").replace("example.test", "evil.test");
    fetcher.serve(URL, evil.as_bytes());
    assert_eq!(
        check(&signer.config(), "1.0.0", &fetcher).await,
        Err(UpdateError::BadSignature)
    );
    // One byte of the signature changed.
    signer.publish(&fetcher, &manifest("1.2.3"));
    let mut sig = STANDARD
        .decode(signer.sign_b64(manifest("1.2.3").as_bytes()))
        .unwrap();
    sig[10] ^= 1;
    fetcher.serve(&format!("{URL}.sig"), STANDARD.encode(sig).as_bytes());
    assert_eq!(
        check(&signer.config(), "1.0.0", &fetcher).await,
        Err(UpdateError::BadSignature)
    );
}

#[tokio::test]
async fn a_manifest_signed_with_another_key_is_refused() {
    let ours = Signer::new();
    let attacker = Signer::new();
    let fetcher = FakeFetcher::new();
    attacker.publish(&fetcher, &manifest("9.9.9"));
    assert_eq!(
        check(&ours.config(), "1.0.0", &fetcher).await,
        Err(UpdateError::BadSignature)
    );
}

#[tokio::test]
async fn a_missing_or_garbled_signature_is_refused() {
    let signer = Signer::new();
    let fetcher = FakeFetcher::new();
    fetcher.serve(URL, manifest("1.2.3").as_bytes());
    assert!(matches!(
        check(&signer.config(), "1.0.0", &fetcher).await,
        Err(UpdateError::Fetch(_))
    ));
    for junk in [&b"not base64 !!"[..], b"", b"AAAA", &[0xff, 0xfe, 0x00]] {
        fetcher.serve(&format!("{URL}.sig"), junk);
        assert_eq!(
            check(&signer.config(), "1.0.0", &fetcher).await,
            Err(UpdateError::BadSignature),
            "{junk:?}"
        );
    }
}

#[tokio::test]
async fn nothing_is_asked_while_the_key_or_address_is_not_set() {
    let signer = Signer::new();
    let fetcher = FakeFetcher::new();
    for config in [
        UpdateConfig {
            public_key_b64: String::new(),
            manifest_url: URL.to_string(),
        },
        UpdateConfig {
            public_key_b64: signer.public_b64(),
            manifest_url: String::new(),
        },
        UpdateConfig {
            public_key_b64: "  ".to_string(),
            manifest_url: "  ".to_string(),
        },
    ] {
        assert_eq!(
            check(&config, "1.0.0", &fetcher).await,
            Ok(UpdateCheck::NotConfigured)
        );
    }
    assert!(fetcher.asked().is_empty(), "no request was made");
}

#[tokio::test]
async fn the_built_in_constants_are_set_together_or_not_at_all() {
    // They are not set yet; this stays true when they are, as long as both are.
    let built_in = UpdateConfig::built_in();
    assert_eq!(built_in.public_key_b64, UPDATE_PUBLIC_KEY_B64);
    assert_eq!(built_in.manifest_url, UPDATE_MANIFEST_URL);
    assert_eq!(
        UPDATE_PUBLIC_KEY_B64.is_empty(),
        UPDATE_MANIFEST_URL.is_empty(),
        "set the key and the address together"
    );
    if UPDATE_MANIFEST_URL.is_empty() {
        let fetcher = FakeFetcher::new();
        assert_eq!(
            check(&built_in, CURRENT_VERSION, &fetcher).await,
            Ok(UpdateCheck::NotConfigured)
        );
    } else {
        assert!(UPDATE_MANIFEST_URL.starts_with("https://"));
    }
    assert!(parse_version(CURRENT_VERSION).is_some());
}

#[tokio::test]
async fn only_https_addresses_and_valid_keys_are_used() {
    let signer = Signer::new();
    let fetcher = FakeFetcher::new();
    let mut config = signer.config();
    config.manifest_url = "http://updates.example.test/manifest.json".to_string();
    assert_eq!(
        check(&config, "1.0.0", &fetcher).await,
        Err(UpdateError::NotHttps)
    );
    assert!(
        fetcher.asked().is_empty(),
        "an http address is never requested"
    );

    for key in [
        "!!!not base64!!!",
        "AAAA",
        &STANDARD.encode([7u8; 31]),
        &STANDARD.encode([7u8; 33]),
    ] {
        let config = UpdateConfig {
            public_key_b64: key.to_string(),
            manifest_url: URL.to_string(),
        };
        assert_eq!(
            check(&config, "1.0.0", &fetcher).await,
            Err(UpdateError::BadKey),
            "{key}"
        );
    }
    assert!(fetcher.asked().is_empty());
}

#[tokio::test]
async fn a_signed_manifest_that_is_not_in_the_expected_form_is_refused() {
    let signer = Signer::new();
    for (body, _why) in [
        ("not json at all", "not json"),
        (
            r#"{"notes":"x","page":"https://example.test/p"}"#,
            "no version",
        ),
        (
            r#"{"version":"1.2.3","page":"http://example.test/p"}"#,
            "page is http",
        ),
        (
            r#"{"version":"1.2.3","page":"javascript:alert(1)"}"#,
            "page is a script",
        ),
        (
            r#"{"version":"1.2","page":"https://example.test/p"}"#,
            "two-part version",
        ),
        (
            r#"{"version":"v1.2.3","page":"https://example.test/p"}"#,
            "v prefix",
        ),
        (
            r#"{"version":"1.2.3-rc1","page":"https://example.test/p"}"#,
            "pre-release",
        ),
        (
            r#"{"version":"01.2.3","page":"https://example.test/p"}"#,
            "leading zero",
        ),
        (
            r#"{"version":"1.2.3.4","page":"https://example.test/p"}"#,
            "four parts",
        ),
    ] {
        let fetcher = FakeFetcher::new();
        signer.publish(&fetcher, body);
        assert!(
            matches!(
                check(&signer.config(), "1.0.0", &fetcher).await,
                Err(UpdateError::BadManifest(_))
            ),
            "{body}"
        );
    }
}

#[tokio::test]
async fn release_notes_are_plain_short_text() {
    let signer = Signer::new();
    let fetcher = FakeFetcher::new();
    let long = "x".repeat(5000);
    let body = format!(
        r#"{{"version":"2.0.0","notes":"a\u001b[31mb\u0007c\nd{long}","page":"https://example.test/p"}}"#
    );
    signer.publish(&fetcher, &body);
    let UpdateCheck::Available(release) = check(&signer.config(), "1.0.0", &fetcher).await.unwrap()
    else {
        panic!("expected an update");
    };
    assert!(
        release.notes.starts_with("a[31mbc\nd"),
        "{:?}",
        release.notes
    );
    assert!(!release.notes.contains('\u{1b}') && !release.notes.contains('\u{7}'));
    assert_eq!(release.notes.chars().count(), 1000);
}

#[tokio::test]
async fn a_failed_fetch_says_why_without_the_address() {
    let signer = Signer::new();
    let fetcher = FakeFetcher::new();
    fetcher.fail(
        URL,
        "Could not reach the service. Check your network, then try again.",
    );
    let error = check(&signer.config(), "1.0.0", &fetcher)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Check your network"));
    assert!(!error.to_string().contains("example.test"));
}

#[test]
fn versions_are_strict_numbers() {
    assert_eq!(parse_version("0.0.0"), Some((0, 0, 0)));
    assert_eq!(parse_version("12.345.6"), Some((12, 345, 6)));
    for bad in [
        "",
        "1",
        "1.2",
        "1.2.3.4",
        "1.2.x",
        "1..3",
        " 1.2.3",
        "1.2.3 ",
        "-1.2.3",
        "+1.2.3",
        "1.2.3-beta",
        "1.2.3+build",
        "01.2.3",
        "1.02.3",
        "99999999999.0.0",
    ] {
        assert_eq!(parse_version(bad), None, "{bad:?}");
    }
}
