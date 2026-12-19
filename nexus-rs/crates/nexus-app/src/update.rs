//! Update checking: is there a newer Nexus, and is the answer really from us?
//!
//! M5 only *checks*. It never downloads or runs anything: a newer version is shown with a
//! link to the release page, and the person decides. When downloading is added, the file
//! must be checked against a hash that sits inside a manifest this module has verified.
//!
//! How it works:
//! * A release manifest (a small JSON file) is published at [`UPDATE_MANIFEST_URL`] with a
//!   detached Ed25519 signature next to it at the same address plus `.sig` (the signature
//!   as base64).
//! * The signature is checked over the exact bytes fetched, *before* the manifest is read
//!   as JSON, with the public key built into this program ([`UPDATE_PUBLIC_KEY_B64`]).
//!   `ring` does the check.
//! * The version in the manifest must be strictly newer than this program's own. An older
//!   or equal one is "up to date", so an old signed manifest cannot talk anyone into a
//!   downgrade.
//! * Nothing about the user is sent: one plain GET for each of the two files.
//!
//! The key and the address below are **not set yet**: there is no release channel, and no
//! signing key exists. While either is empty the check says so and makes no request.

use std::future::Future;
use std::pin::Pin;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD;
use ring::signature::{ED25519, UnparsedPublicKey};
use serde::Deserialize;

/// NOT SET. The release public key: the base64 of the 32 raw bytes of an Ed25519 public
/// key. Until a key is generated (kept offline, never in this repository) and put here,
/// update checking is switched off.
pub const UPDATE_PUBLIC_KEY_B64: &str = "";

/// NOT SET. The https address of the signed release manifest. The signature is at the
/// same address with `.sig` added.
pub const UPDATE_MANIFEST_URL: &str = "";

/// The version of this program.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Where to look and which key to trust. [`UpdateConfig::built_in`] is the real one; tests
/// build their own with a key made for the test.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateConfig {
    pub public_key_b64: String,
    pub manifest_url: String,
}

impl UpdateConfig {
    pub fn built_in() -> UpdateConfig {
        UpdateConfig {
            public_key_b64: UPDATE_PUBLIC_KEY_B64.to_string(),
            manifest_url: UPDATE_MANIFEST_URL.to_string(),
        }
    }

    pub fn is_configured(&self) -> bool {
        !self.public_key_b64.trim().is_empty() && !self.manifest_url.trim().is_empty()
    }
}

pub type Fut<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Fetches one file. The real one is [`HttpsFetcher`]; tests serve fixtures.
pub trait Fetcher: Send + Sync {
    fn get<'a>(&'a self, url: &'a str) -> Fut<'a, Result<Vec<u8>, String>>;
}

/// The real fetcher: https only, no redirects, a timeout and a size cap.
pub struct HttpsFetcher;

impl Fetcher for HttpsFetcher {
    fn get<'a>(&'a self, url: &'a str) -> Fut<'a, Result<Vec<u8>, String>> {
        Box::pin(async move {
            nexus_auth::fetch_https(url)
                .await
                .map_err(|error| error.to_string())
        })
    }
}

/// A newer version that has been verified.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub notes: String,
    /// An https page where the release can be read and downloaded.
    pub page: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheck {
    /// No key or address is set in this build, so nothing was asked.
    NotConfigured,
    /// The signed manifest is no newer than this program.
    UpToDate,
    Available(Release),
}

/// Why a check failed. Each has a fixed sentence: no address, key or file content in it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateError {
    /// The key built into this program cannot be read.
    BadKey,
    /// The manifest address is not https.
    NotHttps,
    /// A file could not be fetched; the text says why, without the address.
    Fetch(String),
    /// The signature is missing, malformed, or not from our key.
    BadSignature,
    /// Signed, but the content is not what a manifest should be.
    BadManifest(&'static str),
}

impl std::fmt::Display for UpdateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::BadKey => f.write_str(
                "The update key built into this copy of Nexus is not valid, so updates cannot be checked.",
            ),
            UpdateError::NotHttps => {
                f.write_str("The update address is not an https address, so Nexus did not use it.")
            }
            UpdateError::Fetch(why) => f.write_str(why),
            UpdateError::BadSignature => f.write_str(
                "The update information was not signed with Nexus's release key, so it was ignored.",
            ),
            UpdateError::BadManifest(why) => write!(
                f,
                "The update information was signed but is not in the form Nexus expects ({why})."
            ),
        }
    }
}

impl std::error::Error for UpdateError {}

#[derive(Deserialize)]
struct Manifest {
    version: String,
    #[serde(default)]
    notes: String,
    page: String,
}

/// Ask for the manifest, verify it, and compare its version with `current`.
pub async fn check(
    config: &UpdateConfig,
    current: &str,
    fetcher: &dyn Fetcher,
) -> Result<UpdateCheck, UpdateError> {
    if !config.is_configured() {
        return Ok(UpdateCheck::NotConfigured);
    }
    let key = decode_key(&config.public_key_b64)?;
    let url = config.manifest_url.trim();
    if !url.to_ascii_lowercase().starts_with("https://") {
        return Err(UpdateError::NotHttps);
    }
    let manifest = fetcher.get(url).await.map_err(UpdateError::Fetch)?;
    let signature = fetcher
        .get(&format!("{url}.sig"))
        .await
        .map_err(UpdateError::Fetch)?;
    verify(&key, &manifest, &signature)?;
    let release = parse(&manifest)?;
    let ours = parse_version(current).ok_or(UpdateError::BadManifest(
        "this copy of Nexus has no usable version",
    ))?;
    let theirs = parse_version(&release.version).ok_or(UpdateError::BadManifest(
        "the version is not a plain number like 1.2.3",
    ))?;
    Ok(if theirs > ours {
        UpdateCheck::Available(release)
    } else {
        UpdateCheck::UpToDate
    })
}

fn decode_key(b64: &str) -> Result<[u8; 32], UpdateError> {
    let bytes = STANDARD
        .decode(b64.trim())
        .map_err(|_| UpdateError::BadKey)?;
    bytes.try_into().map_err(|_| UpdateError::BadKey)
}

/// Check `signature` (base64 of 64 bytes) over exactly `manifest`.
fn verify(key: &[u8; 32], manifest: &[u8], signature: &[u8]) -> Result<(), UpdateError> {
    let text = std::str::from_utf8(signature).map_err(|_| UpdateError::BadSignature)?;
    let signature = STANDARD
        .decode(text.trim())
        .map_err(|_| UpdateError::BadSignature)?;
    UnparsedPublicKey::new(&ED25519, key)
        .verify(manifest, &signature)
        .map_err(|_| UpdateError::BadSignature)
}

/// Read a manifest that has already been verified.
fn parse(manifest: &[u8]) -> Result<Release, UpdateError> {
    let manifest: Manifest = serde_json::from_slice(manifest)
        .map_err(|_| UpdateError::BadManifest("it is not the expected JSON"))?;
    if !manifest.page.to_ascii_lowercase().starts_with("https://") {
        return Err(UpdateError::BadManifest(
            "the release page is not an https address",
        ));
    }
    // The notes are shown as plain text: keep them short and free of control characters.
    let notes: String = manifest
        .notes
        .chars()
        .filter(|c| !c.is_control() || *c == '\n')
        .take(1000)
        .collect();
    Ok(Release {
        version: manifest.version,
        notes: notes.trim().to_string(),
        page: manifest.page,
    })
}

/// `MAJOR.MINOR.PATCH` and nothing else: no `v`, no pre-release or build suffix, no leading
/// zeros. Anything looser is refused rather than guessed at.
pub fn parse_version(text: &str) -> Option<(u32, u32, u32)> {
    let mut parts = text.split('.');
    let mut next = || {
        let part = parts.next()?;
        let plain = !part.is_empty()
            && part.bytes().all(|b| b.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'));
        if plain {
            part.parse::<u32>().ok()
        } else {
            None
        }
    };
    let version = (next()?, next()?, next()?);
    parts.next().is_none().then_some(version)
}
