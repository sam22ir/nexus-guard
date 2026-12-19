//! Services the user added by hand (`added-services.json`), and the shared handle that
//! keeps a running server's catalog current.
//!
//! The file is `{"version":1,"services":[{"id","name","mcp_url"}]}` in the config folder,
//! written atomically and `0600`. It holds no secret: a name, an id made from it and a
//! public https address with no query string. Rules, each pinned by a test:
//!
//! - A missing file is an empty list. A file that cannot be trusted (not JSON, another
//!   version, an unknown field, too big, too many entries, any entry that is invalid, a
//!   duplicate, or one that clashes with a built-in) is [`CustomError::Damaged`]. It is
//!   never overwritten and never partly used, so a hand edit is not lost and a bad entry
//!   cannot slip in beside good ones.
//! - An added service can never take a built-in's id, nor a built-in's name (case and
//!   punctuation ignored: "Git-Hub" is "GitHub"), nor the id `nexus`.
//! - The address passes [`is_safe_custom_url`]: https, public host, no sign-in details, no
//!   port, no fragment, no query string.
//!
//! [`CatalogSource`] re-reads the file on every use (see its docs for why).

use std::fmt;
use std::io::{self, Read};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::catalog::{Catalog, CatalogError, is_safe_custom_url, normalize_service};
use crate::config_dir::ConfigPaths;
use crate::fsutil::{atomic_write, create_private_dir_all};

const FILE_VERSION: u64 = 1;
/// The largest `added-services.json` Nexus reads.
pub const MAX_FILE_BYTES: u64 = 64 * 1024;
/// The most services a person can add.
pub const MAX_SERVICES: usize = 50;
pub const MAX_NAME_CHARS: usize = 64;
const MAX_ID_CHARS: usize = 40;
/// Ids a person cannot take even though no built-in has them.
const RESERVED_IDS: &[&str] = &["nexus"];

/// One service the user added.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomService {
    pub id: String,
    pub name: String,
    pub mcp_url: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct CustomFile {
    version: u64,
    services: Vec<CustomService>,
}

#[derive(Debug)]
pub enum CustomError {
    /// `added-services.json` exists but cannot be trusted. Nothing was changed.
    Damaged(String),
    /// What the person typed is not acceptable. The text says why, in plain words.
    Invalid(String),
    NotFound,
    Io(io::Error),
}

impl fmt::Display for CustomError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CustomError::Damaged(why) => write!(
                f,
                "Nexus could not read the services you added ({why}). Nothing was changed. Fix or delete added-services.json in the Nexus folder."
            ),
            CustomError::Invalid(why) => f.write_str(why),
            CustomError::NotFound => f.write_str("That service is not in your added services."),
            CustomError::Io(e) => write!(f, "Nexus could not save the services you added: {e}"),
        }
    }
}

impl std::error::Error for CustomError {}

impl From<io::Error> for CustomError {
    fn from(e: io::Error) -> Self {
        CustomError::Io(e)
    }
}

/// Letters and digits only, lowercase: how names are compared for look-alikes.
fn fold(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

/// An id made from a name: lowercase ASCII letters and digits with single dashes. A name
/// with no ASCII letter or digit in it (for example one in another script) gets
/// `custom-` and six hex digits of a hash of the name, so it still has a stable id.
pub fn slug_for(name: &str) -> String {
    let mut slug = String::new();
    for c in name.trim().chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') && !slug.is_empty() {
            slug.push('-');
        }
    }
    let mut slug: String = slug.chars().take(MAX_ID_CHARS).collect();
    while slug.ends_with('-') {
        slug.pop();
    }
    if slug.is_empty() {
        // FNV-1a, 24 bits: stable, no dependency, not a security measure.
        let mut hash: u32 = 0x811c_9dc5;
        for b in name.trim().bytes() {
            hash ^= u32::from(b);
            hash = hash.wrapping_mul(0x0100_0193);
        }
        slug = format!("custom-{:06x}", hash & 0x00ff_ffff);
    }
    slug
}

fn check_name(raw: &str) -> Result<String, CustomError> {
    let name = raw.trim();
    if name.is_empty() {
        return Err(CustomError::Invalid("A service needs a name.".to_string()));
    }
    if name.chars().count() > MAX_NAME_CHARS {
        return Err(CustomError::Invalid(format!(
            "A service name can have at most {MAX_NAME_CHARS} characters."
        )));
    }
    if name.chars().any(char::is_control) {
        return Err(CustomError::Invalid(
            "A service name cannot contain line breaks or control characters.".to_string(),
        ));
    }
    Ok(name.to_string())
}

/// Check one entry against the built-ins and the entries before it.
fn check_entry(
    entry: &CustomService,
    built_in: &Catalog,
    earlier: &[CustomService],
) -> Result<(), CustomError> {
    let name = check_name(&entry.name)?;
    let looks_like = fold(&name);
    if looks_like.is_empty() {
        return Err(CustomError::Invalid(
            "A service name needs at least one letter or digit.".to_string(),
        ));
    }
    let taken = |what: &str| {
        CustomError::Invalid(format!(
            "Nexus already has a service called {what}. Choose another name, so one service is never mistaken for the other."
        ))
    };
    if built_in
        .services()
        .any(|s| fold(&s.name) == looks_like || fold(&s.id) == looks_like)
    {
        return Err(taken(&format!("'{name}'")));
    }
    if RESERVED_IDS.contains(&entry.id.as_str()) || looks_like == "nexus" {
        return Err(taken("Nexus"));
    }
    if earlier
        .iter()
        .any(|e| e.id == entry.id || fold(&e.name) == looks_like)
    {
        return Err(CustomError::Invalid(format!(
            "You already added a service called '{name}'."
        )));
    }
    if entry.id != normalize_service(&entry.id) {
        return Err(CustomError::Invalid(
            "The service id must be lowercase.".to_string(),
        ));
    }
    if !is_safe_custom_url(&entry.mcp_url) {
        return Err(CustomError::Invalid(
            "The address must be a public https address (like https://mcp.example.com/mcp) with no sign-in details, no port, no # part and no ? part."
                .to_string(),
        ));
    }
    // The id rules (plain characters, not a built-in's) live in one place.
    Catalog::builtin()
        .add_custom(&entry.id, &name, Some(&entry.mcp_url))
        .map_err(|e| match e {
            CatalogError::Exists(id) => taken(&format!("the id '{id}'")),
            other => CustomError::Invalid(other.to_string()),
        })
}

fn check_all(services: &[CustomService]) -> Result<(), CustomError> {
    if services.len() > MAX_SERVICES {
        return Err(CustomError::Damaged(format!(
            "it lists more than {MAX_SERVICES} services"
        )));
    }
    let built_in = Catalog::builtin();
    for (index, entry) in services.iter().enumerate() {
        check_entry(entry, &built_in, &services[..index])
            .map_err(|e| CustomError::Damaged(plain(&e)))?;
    }
    Ok(())
}

/// The reason inside an error, without the "Nexus could not read…" frame.
fn plain(error: &CustomError) -> String {
    match error {
        CustomError::Invalid(why) => why.trim_end_matches('.').to_string(),
        other => other.to_string(),
    }
}

/// Read `added-services.json`. A missing file is an empty list.
pub fn load(paths: &ConfigPaths) -> Result<Vec<CustomService>, CustomError> {
    let file = match std::fs::File::open(paths.custom_services()) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(CustomError::Io(e)),
    };
    let mut text = String::new();
    // One byte over the cap tells "exactly at the cap" from "bigger".
    file.take(MAX_FILE_BYTES + 1)
        .read_to_string(&mut text)
        .map_err(|_| CustomError::Damaged("it is not readable text".to_string()))?;
    if text.len() as u64 > MAX_FILE_BYTES {
        return Err(CustomError::Damaged(format!(
            "it is larger than {} KiB",
            MAX_FILE_BYTES / 1024
        )));
    }
    let parsed: CustomFile = serde_json::from_str(&text)
        .map_err(|_| CustomError::Damaged("it is not the expected format".to_string()))?;
    if parsed.version != FILE_VERSION {
        return Err(CustomError::Damaged(
            "it is from a different version of Nexus".to_string(),
        ));
    }
    check_all(&parsed.services)?;
    Ok(parsed.services)
}

/// Write the list. Every entry is checked again first, so the file never holds one that
/// [`load`] would refuse.
pub fn save(paths: &ConfigPaths, services: &[CustomService]) -> Result<(), CustomError> {
    check_all(services)?;
    let body = serde_json::to_vec_pretty(&CustomFile {
        version: FILE_VERSION,
        services: services.to_vec(),
    })
    .map_err(|e| io::Error::other(e.to_string()))?;
    create_private_dir_all(&paths.dir())?;
    atomic_write(&paths.custom_services(), &body)?;
    Ok(())
}

/// Add a service by name and address. The id is made from the name ([`slug_for`]). A name
/// that is taken, or looks like a built-in's, is refused, never renamed behind the
/// person's back.
pub fn add(paths: &ConfigPaths, name: &str, mcp_url: &str) -> Result<CustomService, CustomError> {
    let mut services = load(paths)?;
    if services.len() >= MAX_SERVICES {
        return Err(CustomError::Invalid(format!(
            "You can add at most {MAX_SERVICES} services. Remove one first."
        )));
    }
    let name = check_name(name)?;
    let entry = CustomService {
        id: slug_for(&name),
        name,
        mcp_url: mcp_url.trim().to_string(),
    };
    check_entry(&entry, &Catalog::builtin(), &services)?;
    services.push(entry.clone());
    save(paths, &services)?;
    Ok(entry)
}

/// Take a service out of the list. This does not touch its accounts: the caller removes
/// those first.
pub fn remove(paths: &ConfigPaths, id: &str) -> Result<CustomService, CustomError> {
    let mut services = load(paths)?;
    let id = normalize_service(id);
    let index = services
        .iter()
        .position(|s| s.id == id)
        .ok_or(CustomError::NotFound)?;
    let removed = services.remove(index);
    save(paths, &services)?;
    Ok(removed)
}

impl Catalog {
    /// The built-in catalog plus these services. The list is checked as [`load`] would.
    pub fn with_added(services: &[CustomService]) -> Result<Catalog, CustomError> {
        check_all(services)?;
        let mut catalog = Catalog::builtin();
        for s in services {
            catalog
                .add_custom(&s.id, &s.name, Some(&s.mcp_url))
                .map_err(|e| CustomError::Damaged(e.to_string()))?;
        }
        Ok(catalog)
    }

    /// The built-in catalog plus whatever `added-services.json` holds.
    pub fn with_custom(paths: &ConfigPaths) -> Result<Catalog, CustomError> {
        Catalog::with_added(&load(paths)?)
    }
}

/// Where a running server (or the panel) gets its catalog.
///
/// A source made with [`CatalogSource::with_custom`] re-reads `added-services.json` on
/// **every** call to [`CatalogSource::current`], the way `accounts.json` and `modes.json`
/// are re-read on every call. A change of modification time and size would miss an atomic
/// replacement of the same size inside one timestamp tick, and a missed *removal* would keep
/// a service the person removed. The file is capped at 64 KiB and absent for most people,
/// so the cost is one failed `open`. A damaged file means the built-in services only, so
/// an account of an added service is refused as unknown until the file is fixed; it never
/// means a half-read list.
#[derive(Clone)]
pub struct CatalogSource {
    base: Arc<Catalog>,
    watch: Option<ConfigPaths>,
}

impl CatalogSource {
    /// A fixed catalog that never changes.
    pub fn fixed(catalog: Catalog) -> CatalogSource {
        CatalogSource {
            base: Arc::new(catalog),
            watch: None,
        }
    }

    /// The built-in catalog plus the services in `paths`' `added-services.json`, re-read on
    /// every use.
    pub fn with_custom(paths: ConfigPaths) -> CatalogSource {
        CatalogSource {
            base: Arc::new(Catalog::builtin()),
            watch: Some(paths),
        }
    }

    /// The catalog as it is now. Take one per request and use it for the whole request, so
    /// two parts of one call never see two catalogs.
    pub fn current(&self) -> Arc<Catalog> {
        self.reload().0
    }

    /// The catalog as it is now, and why the added services were not used (if they were not).
    pub fn reload(&self) -> (Arc<Catalog>, Option<CustomError>) {
        let Some(paths) = &self.watch else {
            return (self.base.clone(), None);
        };
        match std::fs::metadata(paths.custom_services()) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return (self.base.clone(), None),
            _ => {}
        }
        match Catalog::with_custom(paths) {
            Ok(catalog) => (Arc::new(catalog), None),
            Err(e) => (self.base.clone(), Some(e)),
        }
    }
}
