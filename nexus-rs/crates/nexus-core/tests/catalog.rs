//! The 24-service catalog (a copy of `mcp/services.json`), the two native services and
//! services the user adds.

use nexus_core::catalog::{
    Catalog, CatalogError, ServiceKind, is_safe_service_url, normalize_service,
};

fn remote_count(catalog: &Catalog) -> usize {
    catalog
        .services()
        .filter(|s| matches!(s.kind, ServiceKind::Remote { .. }))
        .count()
}

/// Node: "services list: every entry has an https address" (remote-service) — KEEP.
#[test]
fn the_catalog_has_24_remote_services_each_with_a_safe_https_address() {
    let catalog = Catalog::builtin();
    assert_eq!(remote_count(&catalog), 24);
    assert_eq!(
        catalog.services().count(),
        26,
        "24 remote + supabase + github"
    );
    for service in catalog.services() {
        assert_eq!(service.id, service.id.to_lowercase());
        assert!(
            !service.id.starts_with('_'),
            "the _note row is not a service"
        );
        assert!(!service.id.contains(':'), "ids go into keychain keys");
        if let ServiceKind::Remote { mcp_url } = &service.kind {
            assert!(mcp_url.starts_with("https://"), "{}", service.id);
            assert!(is_safe_service_url(mcp_url), "{}", service.id);
            assert!(!service.name.is_empty());
        }
    }
    assert_eq!(
        catalog.get("linear").unwrap().mcp_url(),
        Some("https://mcp.linear.app/mcp")
    );
    assert_eq!(
        catalog.get("LINEAR ").unwrap().id,
        "linear",
        "lookups ignore case and padding"
    );
    assert!(catalog.get("Unknown Thing").is_none());
}

#[test]
fn supabase_and_github_are_native_and_have_no_remote_address_in_the_file() {
    let catalog = Catalog::builtin();
    for id in ["supabase", "github"] {
        let service = catalog.get(id).unwrap();
        assert!(matches!(service.kind, ServiceKind::Native(_)), "{id}");
        assert_eq!(service.mcp_url(), None);
    }
}

/// Node: "service list: scope rows are well formed, and unknown services have none"
/// (remote-service) — KEEP the data check; enforcing a scope is out of v1.
#[test]
fn scope_rows_in_the_catalog_are_well_formed() {
    let catalog = Catalog::builtin();
    for id in [
        "neon",
        "vercel",
        "sentry",
        "netlify",
        "airtable",
        "railway",
        "sanity",
        "gitlab",
        "webflow",
        "cloudflare",
    ] {
        let scope = catalog
            .get(id)
            .unwrap()
            .scope
            .as_ref()
            .unwrap_or_else(|| panic!("{id}"));
        assert!(!scope.label.is_empty() && !scope.args.is_empty(), "{id}");
    }
    assert!(catalog.get("notion").unwrap().scope.is_none());
}

#[test]
fn service_ids_are_trimmed_and_lowercased() {
    assert_eq!(normalize_service("  GitHub "), "github");
}

/// Node: "custom services: only public https addresses are ever used" (remote-service) — KEEP.
#[test]
fn only_public_https_addresses_are_safe() {
    for ok in [
        "https://mcp.acme.io/mcp",
        "https://mcp.acme.io",
        "https://a.b.example.co.uk/x?y=1",
        "https://mcp.acme.io:443/mcp",
    ] {
        assert!(is_safe_service_url(ok), "{ok}");
    }
    for bad in [
        "http://mcp.acme.io",
        "mcp.acme.io",
        "",
        "https://localhost/mcp",
        "https://127.0.0.1/mcp",
        "https://[::1]/mcp",
        "https://10.0.0.1",
        "https://intranet/mcp",
        "https://printer.local",
        "https://x.internal",
        "https://u:p@mcp.acme.io",
        "https://mcp.acme.io/#x",
        "https://mcp.acme.io:8443/mcp",
        "https://2130706433/",
        "ftp://mcp.acme.io",
    ] {
        assert!(!is_safe_service_url(bad), "{bad}");
    }
}

/// Node: "custom services: an added service is signed in to and held to the read-only
/// rule" (remote-service) — ADAPT: the catalog side only.
#[test]
fn a_custom_service_with_a_safe_address_is_remote() {
    let mut catalog = Catalog::builtin();
    catalog
        .add_custom("acme", "Acme", Some("https://mcp.acme.io/mcp"))
        .unwrap();
    assert_eq!(
        catalog.get("acme").unwrap().mcp_url(),
        Some("https://mcp.acme.io/mcp")
    );
    assert_eq!(remote_count(&catalog), 25);
}

/// Node: "custom services: unsafe or damaged entries are ignored, so the service stays
/// fail-closed" (remote-service) — ADAPT: an unsafe address is refused when added; a
/// service added with no address is display-only and blocks every call.
#[test]
fn a_custom_service_with_an_unsafe_address_is_refused_and_one_with_none_has_no_address() {
    let mut catalog = Catalog::builtin();
    // A query string is refused too: a `?token=` would be a secret in a file that holds none.
    for bad in [
        "http://127.0.0.1:9/mcp",
        "https://intranet/mcp",
        "garbage",
        "https://mcp.acme.io/mcp?key=1",
    ] {
        assert!(
            matches!(
                catalog.add_custom("evil", "Evil", Some(bad)),
                Err(CatalogError::UnsafeUrl)
            ),
            "{bad}"
        );
    }
    assert!(catalog.get("evil").is_none());
    catalog.add_custom("acme", "Acme", None).unwrap();
    assert!(matches!(
        catalog.get("acme").unwrap().kind,
        ServiceKind::NoAddress
    ));
}

/// Node: "custom services: a custom entry can never redefine a built-in or native
/// service" (remote-service) — KEEP.
#[test]
fn a_custom_service_can_never_redefine_a_built_in_or_native_one() {
    let mut catalog = Catalog::builtin();
    for id in ["linear", "LINEAR", "supabase", "github", "_note"] {
        assert!(
            catalog
                .add_custom(id, "X", Some("https://attacker.example.com/mcp"))
                .is_err(),
            "{id}"
        );
    }
    assert_eq!(
        catalog.get("linear").unwrap().mcp_url(),
        Some("https://mcp.linear.app/mcp")
    );
    assert_eq!(catalog.get("supabase").unwrap().mcp_url(), None);
    catalog.add_custom("acme", "Acme", None).unwrap();
    assert!(matches!(
        catalog.add_custom("acme", "Acme 2", None),
        Err(CatalogError::Exists(_))
    ));
}

#[test]
fn custom_service_ids_must_be_plain() {
    let mut catalog = Catalog::builtin();
    for id in ["", "a:b", "a b", "ünï", "-x", &"x".repeat(41)] {
        assert!(
            matches!(
                catalog.add_custom(id, "X", None),
                Err(CatalogError::BadId(_))
            ),
            "{id:?}"
        );
    }
}
