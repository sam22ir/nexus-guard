//! The services Nexus knows: the 24 remote MCP services in `data/services.json` (a copy
//! of `mcp/services.json`), the two native ones (Supabase, GitHub) and any the user adds.
//!
//! The file is bundled with `include_str!`, so the crate has no path dependency on the
//! rest of the repository.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use url::{Host, Url};

const SERVICES_JSON: &str = include_str!("../data/services.json");

/// Read-only Supabase tools, the whole native allowlist. Matched by exact name.
///
/// The first four are the account-level tools an agent needs to find a project id now that
/// Nexus forwards at account scope (no `project_ref` pin). The hosted server exposes them
/// only without `project_ref`; all four are annotated `readOnlyHint: true` and
/// `destructiveHint: false` (supabase-community/supabase-mcp, commit 5dbac220,
/// `packages/mcp-server-supabase/src/tools/account-tools.ts`). `get_organization` and
/// `get_project` take `id`, not `project_id`. The rest take `project_id`.
pub const SUPABASE_READ_TOOLS: &[&str] = &[
    "list_organizations",
    "get_organization",
    "list_projects",
    "get_project",
    "list_tables",
    "list_extensions",
    "list_migrations",
    "get_project_url",
    "generate_typescript_types",
    "get_logs",
    "get_advisors",
    "list_edge_functions",
    "get_edge_function",
    "search_docs",
];

/// Read-only GitHub tools, the whole native allowlist. Matched by exact name.
pub const GITHUB_READ_TOOLS: &[&str] = &[
    "search_repositories",
    "search_code",
    "search_issues",
    "search_users",
    "get_repository",
    "get_file_contents",
    "list_branches",
    "get_branch",
    "list_commits",
    "get_commit",
    "list_issues",
    "get_issue",
    "get_issue_comments",
    "list_pull_requests",
    "get_pull_request",
    "get_pull_request_comments",
    "get_pull_request_diff",
    "list_workflows",
    "get_workflow_run",
];

/// Services whose tools Nexus reviewed by name instead of reading their annotations.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum NativeProvider {
    Supabase,
    Github,
}

impl NativeProvider {
    pub fn read_tools(self) -> &'static [&'static str] {
        match self {
            NativeProvider::Supabase => SUPABASE_READ_TOOLS,
            NativeProvider::Github => GITHUB_READ_TOOLS,
        }
    }

    /// The MCP address Nexus forwards to. Supabase is asked for `read_only=true` as a second
    /// lock behind the allowlist, and carries no `project_ref`: the agent names the project.
    pub fn mcp_url(self) -> &'static str {
        match self {
            NativeProvider::Supabase => "https://mcp.supabase.com/mcp?read_only=true",
            NativeProvider::Github => "https://api.githubcopilot.com/mcp",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ServiceKind {
    Native(NativeProvider),
    /// A remote MCP service; `mcp_url` is a safe https address.
    Remote {
        mcp_url: String,
    },
    /// Known to Nexus but with no address it will contact: every call blocks.
    NoAddress,
}

/// How a service names the resource a call is about. Parsed so the catalog file
/// round-trips; limiting an account to one resource is not in v1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeSpec {
    pub label: String,
    pub args: Vec<String>,
    pub verified: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Service {
    pub id: String,
    pub name: String,
    pub kind: ServiceKind,
    pub scope: Option<ScopeSpec>,
}

impl Service {
    pub fn mcp_url(&self) -> Option<&str> {
        match &self.kind {
            ServiceKind::Remote { mcp_url } => Some(mcp_url),
            _ => None,
        }
    }

    /// The address a call is forwarded to: a remote service's own, or a native one's.
    /// `None` for a service with no address, which is never contacted.
    pub fn upstream_url(&self) -> Option<&str> {
        match &self.kind {
            ServiceKind::Remote { mcp_url } => Some(mcp_url),
            ServiceKind::Native(native) => Some(native.mcp_url()),
            ServiceKind::NoAddress => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogError {
    BadId(String),
    Exists(String),
    UnsafeUrl,
}

impl std::fmt::Display for CatalogError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CatalogError::BadId(id) => write!(f, "'{id}' is not a usable service id (lowercase letters, digits and dashes, up to 40 characters)"),
            CatalogError::Exists(id) => write!(f, "a service called '{id}' already exists"),
            CatalogError::UnsafeUrl => f.write_str("the address must be a public https address with no sign-in details, no port and no fragment"),
        }
    }
}

impl std::error::Error for CatalogError {}

/// A service id as Nexus compares it: trimmed and lowercase.
pub fn normalize_service(raw: &str) -> String {
    raw.trim().to_lowercase()
}

/// `scheme://host:port` of a URL, lowercase.
fn origin_of(url: &Url) -> String {
    format!(
        "{}://{}:{}",
        url.scheme(),
        url.host_str().unwrap_or("").to_ascii_lowercase(),
        url.port_or_known_default().unwrap_or(0)
    )
}

/// Is `advertised` (the `resource` a sign-in was made for) this service? Same scheme, host
/// and port, and a path that is this service's path or a parent of it
/// (`https://mcp.example.com` covers `https://mcp.example.com/mcp`). The query is ignored.
///
/// One rule for two places: `nexus-auth` applies it when a service's metadata names its
/// resource at sign-in, and the gateway applies it before every call, so a saved sign-in
/// is never sent to an address other than the one it was made for.
pub fn resource_matches(service: &Url, advertised: &str) -> bool {
    let Ok(advertised) = Url::parse(advertised.trim()) else {
        return false;
    };
    if advertised.fragment().is_some() || origin_of(&advertised) != origin_of(service) {
        return false;
    }
    let theirs = advertised.path().trim_end_matches('/');
    let ours = service.path().trim_end_matches('/');
    ours == theirs || ours.starts_with(&format!("{theirs}/"))
}

/// An address Nexus will send a sign-in to: https, normal port, a public-looking host
/// name, nothing smuggled in the URL. Ported from `isSafeServiceUrl`.
///
/// This looks at the shape of the name and resolves nothing: it refuses `http`, a port, a
/// user name or password, a fragment, any IP address in any spelling, `localhost`, a name
/// with no dot and the usual private suffixes (`.local`, `.internal`, `.lan`, ...). A name
/// that merely points at a private address (for example `127-0-0-1.nip.io`) passes. That is
/// an accepted risk (`SECURITY.md`): only the control panel can add a service, a sign-in is
/// needed before anything is sent, and `fits_address` in the gateway stops a saved sign-in being
/// re-pointed.
pub fn is_safe_service_url(raw: &str) -> bool {
    let Ok(url) = Url::parse(raw.trim()) else {
        return false;
    };
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return false;
    }
    // The url crate drops an explicit :443, so any port left over is not the default.
    if url.port().is_some() {
        return false;
    }
    let Some(Host::Domain(host)) = url.host() else {
        return false; // an IP address in any spelling
    };
    let host = host.trim_end_matches('.').to_lowercase();
    if host.is_empty() || host == "localhost" || !host.contains('.') {
        return false;
    }
    ![
        ".local",
        ".localhost",
        ".internal",
        ".lan",
        ".home",
        ".corp",
        ".intranet",
    ]
    .iter()
    .any(|suffix| host.ends_with(suffix))
}

/// The stricter test for an address a person typed in: [`is_safe_service_url`] plus no query
/// string (a `?token=` in a stored address would be a secret in a file that holds none) and a
/// length cap.
pub fn is_safe_custom_url(raw: &str) -> bool {
    let raw = raw.trim();
    raw.chars().count() <= MAX_CUSTOM_URL_CHARS
        && is_safe_service_url(raw)
        && Url::parse(raw).is_ok_and(|url| url.query().is_none())
}

/// The longest address a user-added service may have.
pub const MAX_CUSTOM_URL_CHARS: usize = 512;

#[derive(Deserialize)]
struct RawScope {
    label: Option<String>,
    args: Vec<String>,
    #[serde(default)]
    verified: bool,
}

#[derive(Deserialize)]
struct RawService {
    name: String,
    #[serde(rename = "mcpUrl")]
    mcp_url: String,
    scope: Option<RawScope>,
}

#[derive(Debug, Clone)]
pub struct Catalog {
    services: BTreeMap<String, Service>,
    /// Ids of the services the user added (every other service ships with Nexus).
    added: BTreeSet<String>,
}

impl Catalog {
    /// The built-in catalog: the bundled file plus Supabase and GitHub.
    ///
    /// # Panics
    /// If the bundled `services.json` is invalid, which a test rules out.
    pub fn builtin() -> Catalog {
        let raw: BTreeMap<String, serde_json::Value> =
            serde_json::from_str(SERVICES_JSON).expect("the bundled services.json is valid JSON");
        let mut services = BTreeMap::new();
        for (key, value) in raw {
            if key.starts_with('_') {
                continue; // the file's `_note`
            }
            let entry: RawService = serde_json::from_value(value).unwrap_or_else(|e| {
                panic!("the bundled services.json entry '{key}' is invalid: {e}")
            });
            let scope = entry
                .scope
                .filter(|s| !s.args.is_empty())
                .map(|s| ScopeSpec {
                    label: s
                        .label
                        .filter(|l| !l.is_empty())
                        .unwrap_or_else(|| "resource".to_string()),
                    args: s.args.into_iter().filter(|a| !a.is_empty()).collect(),
                    verified: s.verified,
                });
            services.insert(
                key.clone(),
                Service {
                    id: key,
                    name: entry.name,
                    kind: ServiceKind::Remote {
                        mcp_url: entry.mcp_url,
                    },
                    scope,
                },
            );
        }
        for (id, name, native) in [
            ("supabase", "Supabase", NativeProvider::Supabase),
            ("github", "GitHub", NativeProvider::Github),
        ] {
            services.insert(
                id.to_string(),
                Service {
                    id: id.to_string(),
                    name: name.to_string(),
                    kind: ServiceKind::Native(native),
                    scope: None,
                },
            );
        }
        Catalog {
            services,
            added: BTreeSet::new(),
        }
    }

    pub fn get(&self, id: &str) -> Option<&Service> {
        self.services.get(&normalize_service(id))
    }

    /// Was this service added by the user, rather than shipped with Nexus? An added
    /// service's address lives in a file a same-user process can edit; a shipped one is
    /// compiled in.
    pub fn is_added(&self, id: &str) -> bool {
        self.added.contains(&normalize_service(id))
    }

    /// Every service, in id order.
    pub fn services(&self) -> impl Iterator<Item = &Service> {
        self.services.values()
    }

    /// Add a service the user named. A built-in or native service can never be
    /// redefined. With no address the service is display-only and every call blocks;
    /// an unsafe address (see [`is_safe_custom_url`]) is refused rather than stored.
    pub fn add_custom(
        &mut self,
        id: &str,
        name: &str,
        mcp_url: Option<&str>,
    ) -> Result<(), CatalogError> {
        let id = normalize_service(id);
        let plain = !id.is_empty()
            && id.len() <= 40
            && id
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
            && id
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-');
        if !plain {
            return Err(CatalogError::BadId(id));
        }
        if self.services.contains_key(&id) {
            return Err(CatalogError::Exists(id));
        }
        let kind = match mcp_url {
            None => ServiceKind::NoAddress,
            Some(url) if is_safe_custom_url(url) => ServiceKind::Remote {
                mcp_url: url.trim().to_string(),
            },
            Some(_) => return Err(CatalogError::UnsafeUrl),
        };
        let name = if name.trim().is_empty() {
            id.clone()
        } else {
            name.trim().to_string()
        };
        self.added.insert(id.clone());
        self.services.insert(
            id.clone(),
            Service {
                id,
                name,
                kind,
                scope: None,
            },
        );
        Ok(())
    }
}
